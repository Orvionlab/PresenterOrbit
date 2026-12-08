use std::{collections::BTreeSet, path::Path, sync::LazyLock};

use prost::encoding;
use prost_reflect::{DescriptorPool, FieldDescriptor, Kind, MessageDescriptor};
use serde_json::Value;

const SCHEMA: &[u8] = include_bytes!("../../assets/propresenter22-workspace.pb");
static POOL: LazyLock<Result<DescriptorPool, prost_reflect::DescriptorError>> =
    LazyLock::new(|| DescriptorPool::decode(SCHEMA));

/// Projects the fields shared by a Loro document and its protobuf export.
pub(super) fn encode(
    name: &str,
    data: &Value,
    source: &Path,
) -> Result<(Vec<u8>, BTreeSet<String>), String> {
    let descriptor = POOL
        .as_ref()
        .map_err(|error| error.to_string())?
        .get_message_by_name(&format!("rv.data.{name}"))
        .ok_or_else(|| format!("ProPresenter protobuf message {name} is unavailable."))?;
    let mut encoder = Encoder {
        source,
        omitted: BTreeSet::new(),
    };
    let bytes = encoder
        .message(&descriptor, data, 0)
        .ok_or_else(|| format!("ProPresenter {name} document is not a map."))?;
    Ok((bytes, encoder.omitted))
}

pub(super) fn encode_rows(
    name: &str,
    rows: &[Value],
    source: &Path,
) -> Result<(Vec<u8>, BTreeSet<String>), String> {
    let mut bytes = Vec::new();
    let mut omitted = BTreeSet::new();
    for row in rows {
        let (fields, missing) = encode(name, row, source)?;
        write_bytes(1, &fields, &mut bytes);
        omitted.extend(missing);
    }
    Ok((bytes, omitted))
}

struct Encoder<'a> {
    source: &'a Path,
    omitted: BTreeSet<String>,
}

impl Encoder<'_> {
    fn message(&mut self, desc: &MessageDescriptor, data: &Value, depth: usize) -> Option<Vec<u8>> {
        if depth >= 64 {
            return None;
        }
        let mut out = Vec::new();
        if desc.full_name() == "rv.data.UUID" {
            if let Some(uuid) = data.as_str() {
                write_bytes(1, uuid.as_bytes(), &mut out);
                return Some(out);
            }
        }
        data.as_object()?;
        let media_url = (desc.full_name() == "rv.data.URL")
            .then(|| self.workspace_media_url(data))
            .flatten();
        for field in desc.fields() {
            if desc.full_name() == "rv.data.Effect.EffectVariable" && field.name() == "int" {
                let source = &data["Type"];
                if let Some(tag @ ("grouping" | "motion" | "motion_style")) =
                    source["__tag"].as_str()
                {
                    if let Some(value) = source[tag][tag]
                        .as_i64()
                        .and_then(|value| i32::try_from(value).ok())
                    {
                        // The reference descriptor predates these Loro option variants.
                        // Carry their enum value through the existing numeric effect slot.
                        let mut option = Vec::new();
                        encoding::int32::encode(1, &value, &mut option);
                        write_bytes(field.number(), &option, &mut out);
                    } else {
                        self.omitted.insert(format!("{}.{}", desc.full_name(), tag));
                    }
                    continue;
                }
            }
            if let Some(url) = media_url
                .as_deref()
                .filter(|_| field.name() == "absolute_string")
            {
                write_bytes(field.number(), url.as_bytes(), &mut out);
                continue;
            }
            if media_url.is_some() && field.name() == "relative_path" {
                continue;
            }
            let Some(input) = value_for_field(desc, &field, data).filter(|input| !input.is_null())
            else {
                continue;
            };
            self.write_field(&field, input, depth + 1, &mut out);
        }
        Some(out)
    }

    fn workspace_media_url(&self, data: &Value) -> Option<String> {
        let local = &data["RelativeFilePath"]["local"];
        if local["root"].as_i64() != Some(10) {
            return None;
        }
        let relative = super::relative_path(local["path"].as_str()?)?;
        if !relative.starts_with("Media") {
            return None;
        }
        url::Url::from_file_path(self.source.join(relative))
            .ok()
            .map(Into::into)
    }

    fn write_field(
        &mut self,
        field: &FieldDescriptor,
        input: &Value,
        depth: usize,
        out: &mut Vec<u8>,
    ) {
        if field.is_map() {
            if input.as_object().is_some_and(|map| !map.is_empty()) {
                self.omitted.insert(field.full_name().to_string());
            }
            return;
        }
        let kind = field.kind();
        let tag = field.number();
        let mut write = |value| {
            // Write explicit protobuf defaults too. Absence and false have different meanings
            // for fields such as Cue.isEnabled in the legacy reader.
            if self.scalar(&kind, tag, value, depth, out).is_none() {
                self.omitted.insert(field.full_name().to_string());
            }
        };
        if !field.is_list() {
            write(input);
            return;
        }
        match input {
            Value::Array(values) => values.iter().for_each(write),
            Value::Object(values) => values.values().for_each(write),
            _ => {
                self.omitted.insert(field.full_name().to_string());
            }
        }
    }

    fn scalar(
        &mut self,
        kind: &Kind,
        tag: u32,
        value: &Value,
        depth: usize,
        out: &mut Vec<u8>,
    ) -> Option<()> {
        match kind {
            Kind::Double => encoding::double::encode(tag, &value.as_f64()?, out),
            Kind::Float => encoding::float::encode(tag, &(value.as_f64()? as f32), out),
            Kind::Int32 | Kind::Enum(_) => {
                encoding::int32::encode(tag, &value.as_i64()?.try_into().ok()?, out)
            }
            Kind::Sint32 => encoding::sint32::encode(tag, &value.as_i64()?.try_into().ok()?, out),
            Kind::Sfixed32 => {
                encoding::sfixed32::encode(tag, &value.as_i64()?.try_into().ok()?, out)
            }
            Kind::Int64 => encoding::int64::encode(tag, &value.as_i64()?, out),
            Kind::Sint64 => encoding::sint64::encode(tag, &value.as_i64()?, out),
            Kind::Sfixed64 => encoding::sfixed64::encode(tag, &value.as_i64()?, out),
            Kind::Uint32 => encoding::uint32::encode(tag, &value.as_u64()?.try_into().ok()?, out),
            Kind::Fixed32 => encoding::fixed32::encode(tag, &value.as_u64()?.try_into().ok()?, out),
            Kind::Uint64 => encoding::uint64::encode(tag, &value.as_u64()?, out),
            Kind::Fixed64 => encoding::fixed64::encode(tag, &value.as_u64()?, out),
            Kind::Bool => encoding::bool::encode(tag, &value.as_bool()?, out),
            Kind::String => write_bytes(tag, value.as_str()?.as_bytes(), out),
            Kind::Bytes => {
                let bytes = value
                    .as_array()?
                    .iter()
                    .map(|byte| u8::try_from(byte.as_u64()?).ok())
                    .collect::<Option<Vec<_>>>()?;
                write_bytes(tag, &bytes, out);
            }
            Kind::Message(desc) => write_bytes(tag, &self.message(desc, value, depth)?, out),
        }
        Some(())
    }
}

fn write_bytes(tag: u32, bytes: &[u8], out: &mut Vec<u8>) {
    encoding::encode_key(tag, encoding::WireType::LengthDelimited, out);
    encoding::encode_varint(bytes.len() as u64, out);
    out.extend_from_slice(bytes);
}

fn value_for_field<'a>(
    desc: &MessageDescriptor,
    field: &FieldDescriptor,
    data: &'a Value,
) -> Option<&'a Value> {
    if desc.full_name() == "rv.data.Slide" && field.name() == "element_build_order" {
        return data
            .get("element_build_order_v2")
            .or_else(|| field_input(field, data));
    }
    if desc.full_name() == "rv.data.Media" && field.name() == "url" {
        // ProPresenter 22 stores the URL with the media type. Migrated media
        // keeps it in the file metadata until a source is set.
        let properties = &data["TypeProperties"];
        if let Some(kind) = properties["__tag"].as_str() {
            let properties = &properties[kind];
            let source = &properties["source"]["SourceType"];
            let url = match source["__tag"].as_str() {
                Some("file") => source["file"].get("url"),
                None => properties["file"].get("local_url"),
                _ => None,
            };
            if let Some(url) = url.filter(|url| !url.is_null()) {
                return Some(url);
            }
        }
    }
    field_input(field, data)
}

fn field_input<'a>(field: &FieldDescriptor, data: &'a Value) -> Option<&'a Value> {
    if let Some(oneof) = field.containing_oneof() {
        if let Some(tagged) = data
            .get(oneof.name())
            .filter(|value| value.get("__tag").is_some())
        {
            let tag = tagged["__tag"].as_str()?;
            if field.name() == tag || field.json_name() == tag {
                return tagged.get(tag);
            }
            return None;
        }
    }
    data.get(field.name())
        .or_else(|| data.get(field.json_name()))
        .or_else(|| {
            let name = field.name().replace('_', "");
            data.as_object()?.iter().find_map(|(key, value)| {
                (key.replace('_', "").eq_ignore_ascii_case(&name)).then_some(value)
            })
        })
}

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{imageops, ImageFormat, ImageReader, Limits};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Cursor, Read},
    path::Path,
};

const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DECODED_BYTES: u64 = 128 * 1024 * 1024;
const INVALID: &str = "Unsupported ProContent sticker animation";

pub(super) fn convert(source: &Path, target: &Path) -> Result<(), String> {
    let mut bytes = Vec::new();
    File::open(source)
        .and_then(|file| file.take(MAX_SOURCE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Err("ProContent sticker exceeds the import size limit".into());
    }
    let animation: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let dimensions = |value: &Value| {
        value
            .as_u64()
            .filter(|size| (1..=2048).contains(size))
            .map(|size| size as u32)
    };
    let width = dimensions(&animation["w"]).ok_or(INVALID)?;
    let height = dimensions(&animation["h"]).ok_or(INVALID)?;
    let count = animation["op"]
        .as_u64()
        .filter(|count| (1..=512).contains(count))
        .ok_or(INVALID)?;
    let fps = animation["fr"]
        .as_u64()
        .filter(|fps| (1..=120).contains(fps))
        .ok_or(INVALID)?;
    let metadata = &animation["meta"];
    if animation["ip"] != 0
        || animation["ddd"] != 0
        || metadata["g"] != "ProContent Sticker Studio"
        || metadata["renderMode"] != "image"
        || metadata["generator"] != "ai-image-sequence-compiler@1"
        || metadata["loop"] != "seamless"
        || u64::from(width) * u64::from(height) * 4 * count > MAX_DECODED_BYTES
    {
        return Err(INVALID.into());
    }
    let assets = animation["assets"].as_array().ok_or(INVALID)?;
    let layers = animation["layers"].as_array().ok_or(INVALID)?;
    if assets.len() as u64 != count || layers.len() as u64 != count {
        return Err(INVALID.into());
    }
    // A uniform scale that covers the canvas can be applied when Orbit draws
    // the object. Preserve the encoded frame size and avoid resizing every frame.
    let frame_size = |asset: &Value| Some((dimensions(&asset["w"])?, dimensions(&asset["h"])?));
    let (output_width, output_height) = frame_size(&assets[0])
        .filter(|&(w, h)| {
            w <= width
                && h <= height
                && w * height == h * width
                && assets.iter().all(|asset| frame_size(asset) == Some((w, h)))
        })
        .unwrap_or((width, height));
    let assets = assets
        .iter()
        .map(|asset| Some((asset["id"].as_str()?, asset)))
        .collect::<Option<HashMap<_, _>>>()
        .filter(|assets| assets.len() as u64 == count)
        .ok_or(INVALID)?;
    let output = tempfile::NamedTempFile::new_in(target.parent().ok_or(INVALID)?)
        .map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(
        BufWriter::new(output.as_file()),
        output_width,
        output_height,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::Fast);
    encoder
        .set_animated(count as u32, 0)
        .map_err(|error| error.to_string())?;
    encoder
        .set_frame_delay(1, fps as u16)
        .map_err(|error| error.to_string())?;
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    for (index, layer) in (0..count).zip(layers.iter().rev()) {
        let asset = assets
            .get(layer["refId"].as_str().ok_or(INVALID)?)
            .ok_or(INVALID)?;
        let asset_width = dimensions(&asset["w"]).ok_or(INVALID)?;
        let asset_height = dimensions(&asset["h"]).ok_or(INVALID)?;
        let expected_opacity = if index == 0 {
            json!([{"h":1,"s":[100],"t":0}, {"h":1,"s":[0],"t":1}])
        } else {
            json!([{"h":1,"s":[0],"t":0}, {"h":1,"s":[100],"t":index}, {"h":1,"s":[0],"t":index+1}])
        };
        let transform = &layer["ks"];
        let scales_to_canvas = |scale: &Value, size: u32, target: u32| {
            scale.as_f64().is_some_and(|scale| {
                (scale * f64::from(size) / 100.0 - f64::from(target)).abs() < 0.01
            })
        };
        let centered = |point: &Value, width: u32, height: u32| {
            point[0].as_f64() == Some(f64::from(width) / 2.0)
                && point[1].as_f64() == Some(f64::from(height) / 2.0)
        };
        if layer["ty"] != 2
            || layer["ddd"] != 0
            || layer["bm"] != 0
            || layer["ip"] != 0
            || layer["op"] != count
            || layer["sr"] != 1
            || layer["st"] != 0
            || layer.get("parent").is_some()
            || layer.get("masksProperties").is_some()
            || layer.get("tt").is_some()
            || layer.get("ef").is_some()
            || ["a", "p", "r", "s"]
                .into_iter()
                .any(|key| transform[key]["a"] != 0)
            || !centered(&transform["a"]["k"], asset_width, asset_height)
            || !centered(&transform["p"]["k"], width, height)
            || transform["r"]["k"] != 0
            || transform["o"]["a"] != 1
            || transform["o"]["k"] != expected_opacity
            || !scales_to_canvas(&transform["s"]["k"][0], asset_width, width)
            || !scales_to_canvas(&transform["s"]["k"][1], asset_height, height)
            || asset["e"] != 1
            || asset["u"] != ""
        {
            return Err(INVALID.into());
        }
        let webp = asset["p"]
            .as_str()
            .and_then(|url| url.strip_prefix("data:image/webp;base64,"))
            .ok_or(INVALID)?;
        let bytes = STANDARD.decode(webp).map_err(|error| error.to_string())?;
        let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::WebP);
        let mut limits = Limits::default();
        limits.max_image_width = Some(asset_width);
        limits.max_image_height = Some(asset_height);
        limits.max_alloc = Some(u64::from(asset_width) * u64::from(asset_height) * 16);
        reader.limits(limits);
        let frame = reader
            .decode()
            .map_err(|error| error.to_string())?
            .into_rgba8();
        if frame.dimensions() != (asset_width, asset_height) {
            return Err(INVALID.into());
        }
        let frame = if frame.dimensions() == (output_width, output_height) {
            frame
        } else {
            imageops::resize(
                &frame,
                output_width,
                output_height,
                imageops::FilterType::Triangle,
            )
        };
        writer
            .write_image_data(frame.as_raw())
            .map_err(|error| error.to_string())?;
    }
    writer.finish().map_err(|error| error.to_string())?;
    output
        .persist_noclobber(target)
        .map_err(|error| error.to_string())?;
    Ok(())
}

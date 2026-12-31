//! Writes the cue structure the importer reads back: presentation groups and arrangements
//! (`parse_groups`, `parse_arrangements`), cue completion settings and notes (`parse_cue`)
//! and the cue's other actions (`decode_action`).

use super::*;
use crate::output_arrangement::{slide_group_marker, slide_section_id, NO_GROUP};
use std::collections::BTreeSet;

/// Set by the workspace exporter on a slide whose `mediaBackgroundId` resolved to a workspace
/// media item; holds that item with its `sourceUrl` replaced by the exported copy.
pub(crate) const MEDIA_BACKGROUND: &str = "exportMediaBackground";

pub(super) struct CueGroups {
    groups: Vec<CueGroup>,
}

struct CueGroup {
    id: String,
    name: String,
    color: Option<String>,
    preset: Option<String>,
    slides: Vec<usize>,
    /// The global group ProPresenter linked, which Orbit may not have.
    application: Option<(String, String)>,
}

/// One ProPresenter group per run of slides sharing an Orbit section, so the master order is
/// unchanged; slides without any group stay outside every group, as ProPresenter allows.
fn application_group(group: &Value) -> Option<(String, String)> {
    let id = group["applicationGroupId"].as_str()?;
    let name = group["applicationGroupName"]
        .as_str()
        .or_else(|| group["name"].as_str())?;
    Some((id.to_string(), name.to_string()))
}

pub(super) fn cue_groups(item: &Value) -> CueGroups {
    let slides = item["slides"].as_array().map_or(&[][..], Vec::as_slice);
    let scope = item["id"].as_str().unwrap_or("presentation");
    let mut groups: Vec<CueGroup> = Vec::new();
    let mut current = None::<(_, usize)>;
    let mut imported = BTreeMap::<_, usize>::new();
    let mut used = BTreeSet::new();
    for (index, slide) in slides.iter().enumerate() {
        let marker = slide_group_marker(slides, index);
        let group_id = marker
            .as_ref()
            .map(|(_, _, id)| id.as_str())
            .filter(|id| *id != NO_GROUP);
        let explicit = slide["sectionId"].as_str();
        if explicit.is_none() && marker.is_none() {
            current = None;
            continue;
        }
        let key = explicit.map(str::to_owned).unwrap_or_else(|| {
            marker.as_ref().map_or_else(
                || slide_section_id(slides, index),
                |(boundary, _, id)| format!("section-{id}-{boundary}"),
            )
        });
        let run = (key.clone(), group_id.map(str::to_owned));
        if let Some((_, group)) = current.as_ref().filter(|(previous, _)| *previous == run) {
            groups[*group].slides.push(index);
            continue;
        }
        // An imported group keeps its identity even when its cues are not consecutive.
        if let Some(group) = imported.get(&run).copied() {
            groups[group].slides.push(index);
            current = Some((run, group));
            continue;
        }
        if explicit.is_some() {
            imported.insert(run.clone(), groups.len());
        }
        current = Some((run, groups.len()));
        let id = Uuid::parse_str(&key)
            .ok()
            .or_else(|| group_id?.strip_prefix("local:")?.parse().ok())
            .map(|id| id.to_string())
            .filter(|id| used.insert(id.clone()))
            .unwrap_or_else(|| derived_uuid(&format!("{scope}/group/{key}/{index}")));
        let declared_groups = item["groups"].as_array().map_or(&[][..], Vec::as_slice);
        let declared = group_id.and_then(|id| {
            declared_groups
                .iter()
                .find(|group| group["sourceId"] == json!(key) && group["id"] == id)
                .or_else(|| declared_groups.iter().find(|group| group["id"] == id))
        });
        let marker = marker
            .as_ref()
            .map(|(_, slide, _)| *slide)
            .filter(|_| group_id.is_some());
        let name = marker
            .and_then(|slide| slide["groupName"].as_str())
            .or_else(|| declared.and_then(|group| group["name"].as_str()))
            .or(group_id)
            .map(str::to_string)
            .unwrap_or_default();
        let color = marker
            .and_then(|slide| slide["groupColor"].as_str())
            .or_else(|| declared.and_then(|group| group["color"].as_str()))
            .map(str::to_string);
        groups.push(CueGroup {
            id,
            name,
            color,
            preset: group_id.map(str::to_owned),
            application: declared.and_then(application_group),
            slides: vec![index],
        });
    }
    // Groups referenced only by arrangements keep their identity.
    for group in item["groups"].as_array().into_iter().flatten() {
        if let Some(id) = group["sourceId"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
        {
            if used.insert(id.to_string()) {
                groups.push(CueGroup {
                    id: id.to_string(),
                    name: group["name"].as_str().unwrap_or_default().to_string(),
                    color: group["color"].as_str().map(str::to_string),
                    preset: group["id"].as_str().map(str::to_string),
                    application: application_group(group),
                    slides: Vec::new(),
                });
            }
        }
    }
    CueGroups { groups }
}

impl CueGroups {
    pub(super) fn encode(
        &self,
        cue_ids: &[Vec<u8>],
        presets: &Map<String, Value>,
        document: &mut Vec<u8>,
    ) {
        for section in &self.groups {
            let mut group = Vec::new();
            put_uuid(1, &section.id, &mut group);
            let preset = section.preset.as_deref().and_then(|id| presets.get(id));
            let name = preset
                .and_then(|p| p["name"].as_str())
                .unwrap_or(&section.name);
            put_string(2, name, &mut group);
            if let Some(color) = preset
                .and_then(|p| p["color"].as_str())
                .or(section.color.as_deref())
            {
                put_color(3, color, &mut group);
            }
            if let Some(id) = preset.and_then(|p| p["id"].as_str()) {
                put_uuid(5, id, &mut group);
                put_string(6, name, &mut group);
            } else if let Some((id, name)) = &section.application {
                put_uuid(5, id, &mut group);
                put_string(6, name, &mut group);
            }
            let mut cue_group = Vec::new();
            put_message(1, group, &mut cue_group);
            for index in &section.slides {
                put_message(2, cue_ids[*index].clone(), &mut cue_group);
            }
            put_message(12, cue_group, document);
        }
    }

    /// The ProPresenter groups that play an Orbit arrangement section, or `None` when the
    /// section's slides are not exactly a set of whole groups.
    pub(super) fn section_groups(&self, item: &Value, section: &str) -> Option<Vec<&str>> {
        let slides = item["slides"].as_array().map_or(&[][..], Vec::as_slice);
        let members = (0..slides.len())
            .filter(|index| {
                slide_section_id(slides, *index) == section
                    || slides[*index]["sectionId"].as_str() == Some(section)
            })
            .collect::<BTreeSet<_>>();
        if members.is_empty() {
            // A section without slides plays nothing in Orbit; only a declared group keeps it.
            return Some(
                self.groups
                    .iter()
                    .filter(|group| group.slides.is_empty() && group.id == section)
                    .map(|group| group.id.as_str())
                    .collect(),
            );
        }
        let groups = self
            .groups
            .iter()
            .filter(|group| group.slides.iter().any(|index| members.contains(index)))
            .collect::<Vec<_>>();
        let covered = groups
            .iter()
            .flat_map(|group| group.slides.iter().copied())
            .collect::<BTreeSet<_>>();
        (covered == members).then(|| groups.iter().map(|group| group.id.as_str()).collect())
    }
}

pub(super) fn derived_uuid(scope: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("presenter-orbit:{scope}").as_bytes(),
    )
    .to_string()
}

fn arrangement_id(item: &Value, id: &str) -> String {
    arrangement_uuid(item["id"].as_str().unwrap_or("presentation"), id)
}

/// The ProPresenter UUID of an Orbit arrangement, shared by presentations and playlist entries.
pub(super) fn arrangement_uuid(item_id: &str, id: &str) -> String {
    Uuid::parse_str(id)
        .map(|id| id.to_string())
        .unwrap_or_else(|_| derived_uuid(&format!("{item_id}/arrangement/{id}")))
}

pub(super) fn encode_arrangements(item: &Value, groups: &CueGroups, document: &mut Vec<u8>) {
    for arrangement in item["arrangements"].as_array().into_iter().flatten() {
        let Some(id) = arrangement["id"].as_str() else {
            continue;
        };
        let mut encoded = Vec::new();
        put_uuid(1, &arrangement_id(item, id), &mut encoded);
        put_string(
            2,
            arrangement["name"].as_str().unwrap_or_default(),
            &mut encoded,
        );
        for section in arrangement["sectionIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            for group in groups.section_groups(item, section).into_iter().flatten() {
                let mut identifier = Vec::new();
                put_string(1, group, &mut identifier);
                put_message(3, identifier, &mut encoded);
            }
        }
        put_message(11, encoded, document);
    }
    if let Some(selected) = item["selectedArrangementId"].as_str().filter(|selected| {
        item["arrangements"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|arrangement| arrangement["id"] == *selected)
    }) {
        put_uuid(10, &arrangement_id(item, selected), document);
    }
}

/// Groups and arrangements that ProPresenter cannot express as whole groups.
pub(crate) fn arrangement_losses(item: &Value, reference: &str, findings: &mut Vec<String>) {
    let groups = cue_groups(item);
    let slides = item["slides"].as_array().map_or(&[][..], Vec::as_slice);
    for (index, group) in item["groups"].as_array().into_iter().flatten().enumerate() {
        let identified = group["sourceId"]
            .as_str()
            .is_some_and(|id| Uuid::parse_str(id).is_ok());
        let used = slides.iter().any(|slide| {
            group["id"].as_str().is_some_and(|id| {
                crate::output_arrangement::slide_group_id(slide).as_deref() == Some(id)
            })
        });
        if !identified && !used {
            findings.push(format!(
                "{reference}/groups/{index}: a group without slides or a ProPresenter identity is not exported"
            ));
        }
    }
    for (index, arrangement) in item["arrangements"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if arrangement["id"].as_str().is_none() {
            findings.push(format!(
                "{reference}/arrangements/{index}: an arrangement without an id is not exported"
            ));
        }
        for section in arrangement["sectionIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if groups.section_groups(item, section).is_none() {
                findings.push(format!(
                    "{reference}/arrangements/{index}/sectionIds/{section}: the section's slides are not a whole ProPresenter group"
                ));
            }
        }
    }
}

/// Writes the cue settings `parse_cue` reads besides its identity, name and enabled state.
pub(super) fn encode_cue_settings(slide: &Value, cue: &mut Vec<u8>) {
    if let Some(target) = slide["completionTargetType"]
        .as_str()
        .and_then(|target| match target {
            "NONE" => Some(0),
            "NEXT" => Some(1),
            "RANDOM" => Some(2),
            "CUE" => Some(3),
            "FIRST" => Some(4),
            _ => None,
        })
    {
        put_varint(3, target, cue);
    }
    if let Some(id) = slide["completionTargetCueId"].as_str() {
        put_uuid(4, id, cue);
    }
    if let Some(action) = slide["completionAction"]
        .as_str()
        .and_then(|action| match action {
            "COMPLETION_ACTION_TYPE_FIRST" => Some(0),
            "COMPLETION_ACTION_TYPE_LAST" => Some(1),
            "COMPLETION_ACTION_TYPE_AFTER_ACTION" => Some(2),
            "AFTER_TIME" | "COMPLETION_ACTION_TYPE_AFTER_TIME" => Some(3),
            _ => None,
        })
    {
        put_varint(5, action, cue);
    }
    if let Some(id) = slide["completionActionId"].as_str() {
        put_uuid(6, id, cue);
    }
    if let Some(seconds) = slide["triggerTimeSeconds"]
        .as_f64()
        .filter(|seconds| seconds.is_finite())
    {
        let mut time = Vec::new();
        put_f64(1, seconds, &mut time);
        put_message(7, time, cue);
    }
    if let Some(seconds) = slide["completionTimeSeconds"]
        .as_f64()
        .filter(|seconds| seconds.is_finite())
    {
        put_f64(13, seconds, cue);
    }
}

pub(super) fn encode_notes(slide: &Value, presentation_slide: &mut Vec<u8>) {
    if let Some(notes) = slide["notes"]
        .as_str()
        .filter(|notes| !notes.is_empty() || slide["notesTextStyle"].is_object())
    {
        let mut encoded = Vec::new();
        let runs = slide["notesRuns"].as_array().map_or(&[][..], Vec::as_slice);
        let paragraph_style = slide["notesTextStyle"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let (fonts, colors, tables, body) = rtf_body(notes, runs, &paragraph_style, None);
        let rtf = format!("{{\\rtf1\\ansi\\uc1{{\\fonttbl{{\\f0 Arial;}}{fonts}}}{{\\colortbl;\\red0\\green0\\blue0;{colors}}}{tables}\\f0 {body}}}");
        put_bytes(1, rtf.as_bytes(), &mut encoded);
        put_message(2, encoded, presentation_slide);
    }
}

/// The cue's actions in their authored order, with the presentation slide action in place of
/// the imported one. Actions that cannot be written are named by `action_losses`.
pub(super) fn encode_actions(
    slide: &Value,
    slide_action: Vec<u8>,
    relative: &BTreeMap<String, String>,
) -> Vec<Vec<u8>> {
    let mut actions = Vec::new();
    let mut slide_action = Some(slide_action);
    for action in slide["actions"].as_array().into_iter().flatten() {
        if action["type"] == "presentation-slide" {
            if let Some(slide_action) = slide_action.take() {
                actions.push(slide_action);
            }
        } else if let Ok(encoded) = encode_action(action, relative) {
            actions.push(encoded);
        }
    }
    if let Some(slide_action) = slide_action {
        actions.insert(0, slide_action);
    }
    if let Some(media) = slide.get(MEDIA_BACKGROUND) {
        if let Ok(encoded) = media_bin_export::encode_media_cue_action(media, slide, relative) {
            actions.push(encoded);
        }
    }
    actions
}

pub(super) fn encode_action(
    action: &Value,
    relative: &BTreeMap<String, String>,
) -> Result<Vec<u8>, String> {
    if action["type"] == "media" {
        return media_bin_export::encode_imported_media_action(action, relative);
    }
    marker_action_export::encode_marker_action(action).map_err(|error| match error {
        marker_action_export::MarkerActionExportError::UnsupportedVariant(reason)
        | marker_action_export::MarkerActionExportError::Invalid(reason) => reason,
    })
}

/// Names the slide actions and media background the cue export cannot write.
pub(crate) fn action_losses(slide: &Value, reference: &str, findings: &mut Vec<String>) {
    for (index, action) in slide["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if action["type"] == "presentation-slide" {
            continue;
        }
        let result = if action["type"] == "media" {
            let losses = media_bin_export::imported_media_action_losses(action);
            if losses.is_empty() {
                // Probe the encoder with the show-relative copy the exporter would make.
                let mut probe = action.clone();
                let source = action["details"]["sourceUrl"].as_str().unwrap_or_default();
                let url = if source.starts_with("file://") {
                    source.to_string()
                } else {
                    url::Url::from_file_path(source)
                        .map_or_else(|_| source.to_string(), String::from)
                };
                probe["details"]["sourceUrl"] = json!(url);
                let relative = BTreeMap::from([(url, "Media/probe".to_string())]);
                media_bin_export::encode_imported_media_action(&probe, &relative)
                    .err()
                    .into_iter()
                    .chain(media_bin_export::skipped_marker_actions(&action["details"]))
                    .chain(media_bin_export::routing_losses(&action["details"]))
                    .collect()
            } else {
                losses
            }
        } else {
            encode_action(action, &BTreeMap::new())
                .err()
                .into_iter()
                .collect()
        };
        for reason in result {
            findings.push(format!("{reference}/actions/{index}: {reason}"));
        }
    }
}

use serde_json::Value;

pub(super) fn render(
    document: &impl crate::WorkspaceRead,
    general: &Value,
    cue: &Value,
    summary: &Value,
    quality: u32,
    transparent: bool,
) -> Result<crate::native_compositor::NativeFrame, String> {
    let source = document
        .presentation(&cue["presentationId"])
        .ok_or("The preview presentation is unavailable.")?;
    let mut item = source.clone();
    if cue["command"] == "playlistCue" {
        let entry = document["playlist"]
            .as_array()
            .and_then(|lists| lists.iter().find(|list| list["id"] == cue["playlistId"]))
            .and_then(|list| list["items"].as_array())
            .and_then(|entries| {
                entries.iter().find(|entry| {
                    entry["id"] == cue["playlistEntryId"]
                        && crate::remote_cues::entry_presentation_id(entry)
                            == cue["presentationId"].as_str()
                })
            })
            .ok_or("The preview playlist occurrence is unavailable.")?;
        item = crate::remote_cues::playlist_entry_item(source, entry);
    }
    let slides = crate::output_arrangement::resolve_live_arrangement_slides(
        &item,
        summary["cueInstanceId"].as_str(),
        cue["playlistEntryId"].as_str(),
    )
    .ok_or("The preview arrangement is unavailable.")?;
    let matches: Vec<_> = slides
        .iter()
        .filter(|slide| {
            slide["id"] == summary["id"]
                && slide["arrangementInstanceId"] == summary["cueInstanceId"]
        })
        .collect();
    let [slide] = matches.as_slice() else {
        return Err("The preview cue occurrence changed; refresh the presentation.".into());
    };
    if super::data::text(slide, "content") != super::data::text(summary, "text")
        || super::data::text(slide, "notes") != super::data::text(summary, "notes")
    {
        return Err("The preview cue content changed; refresh the presentation.".into());
    }
    let theme = crate::authoring::slide_theme_ref(document, slide);
    let (width, height) = size(slide, theme, quality)?;
    let mut scene = crate::Host::cue_preview_scene(
        document,
        general,
        &item,
        slide,
        super::data::text(cue, "playlistId"),
    )?;
    if transparent {
        scene["backgroundCss"] = "transparent".into();
    }
    crate::native_compositor::render_scene_still(&scene, width, height)
}

fn size(slide: &Value, theme: Option<&Value>, quality: u32) -> Result<(usize, usize), String> {
    for key in ["width", "height"] {
        if slide.get(key).is_some_and(|value| {
            value
                .as_f64()
                .is_none_or(|value| !value.is_finite() || value <= 0.0)
        }) {
            return Err(format!("Slide preview {key} must be finite and positive."));
        }
    }
    let (width, height) = crate::authoring::slide_size(slide, theme);
    let longest = f64::from(quality);
    let scale = longest / width.max(height);
    Ok((
        (width * scale).round().max(1.0) as usize,
        (height * scale).round().max(1.0) as usize,
    ))
}

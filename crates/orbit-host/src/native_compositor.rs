use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

use image::{codecs::png::PngEncoder, DynamicImage, ExtendedColorType, ImageEncoder};
use serde_json::{json, Map, Value};

use crate::native_media_effects::{for_each_row, lanes, whole, View};
use crate::native_render::{
    scrolling_is_active, CutOutBackdrop, NativeImageFrame, NativeRenderRuntime, VideoDecoding,
};
use crate::native_transitions;
use crate::output_playback::scroll_content_key_for_value;
use crate::scene::{
    parse_scene_slide, parse_scene_slide_with_build_layers, SceneLayer, SceneLayerKind, SceneSlide,
};
use crate::shared_background::{self, Background};

#[path = "native_chart.rs"]
mod native_chart;
#[path = "native_fill_playback.rs"]
mod native_fill_playback;
pub(crate) use native_fill_playback::PropVideoSettings;
#[path = "native_linked_text.rs"]
mod native_linked_text;
pub(crate) use native_linked_text::{format_timer_value_with_style, format_wall_clock_timer};
#[path = "native_object_builds.rs"]
mod native_object_builds;
#[path = "native_object_effects.rs"]
mod native_object_effects;
#[path = "native_object_links.rs"]
mod native_object_links;
#[path = "native_stage_previews.rs"]
mod native_stage_previews;

pub fn validate_chord_chart(content: &Value) -> Result<(), String> {
    native_chart::validate(content)
}

pub fn validate_stage_previews(content: &Value) -> Result<(), String> {
    native_stage_previews::validate(content)
}

pub fn validate_stage_preview_fields(content: &Value) -> Result<(), String> {
    native_stage_previews::validate_fields(content)
}

pub fn validate_object_color_effects(
    object: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    for prefix in ["media", "mediaFill"] {
        for (suffix, min, max) in [
            ("Hue", -180.0, 180.0),
            ("Saturation", 0.0, 2.0),
            ("Brightness", -1.0, 1.0),
            ("Contrast", 0.0, 2.0),
        ] {
            let field = format!("{prefix}{suffix}");
            if let Some(value) = object.get(&field) {
                let number = value
                    .as_f64()
                    .filter(|number| number.is_finite() && *number >= min && *number <= max);
                if number.is_none() {
                    return Err(format!(
                        "{field} must be a finite number between {min} and {max}."
                    ));
                }
            }
        }
        if let Some(chain) = object.get(&format!("{prefix}Effects")) {
            crate::native_media_effects::validate_chain(chain)?;
        }
    }
    Ok(())
}

pub use native_fill_playback::slide_fill_media;

/// Resolve the visual media for a still without executing the slide's actions.
pub fn slide_preview_media(
    workspace: &impl crate::WorkspaceRead,
    slide: &Value,
    live_id: Option<&str>,
) -> Option<Value> {
    let mut fields = preview_asset(workspace, slide);
    if let Some(input) = preview_video_input(workspace, slide, live_id) {
        fields.get_or_insert_with(|| json!({}))["videoInputSlide"] = input;
    }
    fields
}

fn preview_video_input(
    workspace: &impl crate::WorkspaceRead,
    slide: &Value,
    live_id: Option<&str>,
) -> Option<Value> {
    let dimension = |key: &str| {
        slide[key]
            .as_f64()
            .filter(|v| *v > 0.)
            .map(|v| v.round() as u32)
    };
    preview_video_input_at(
        workspace,
        slide,
        live_id,
        dimension("width")?,
        dimension("height")?,
    )
}

pub(crate) fn preview_video_input_at(
    workspace: &impl crate::WorkspaceRead,
    slide: &Value,
    live_id: Option<&str>,
    width: u32,
    height: u32,
) -> Option<Value> {
    let action = slide["actions"]
        .as_array()?
        .iter()
        .rev()
        .find(|a| a["type"] == "video-input" && a["enabled"] != false)?;
    let id = action["targetId"].as_str()?;
    let input = workspace["videoInputs"]
        .as_array()?
        .iter()
        .find(|i| i["id"] == id)?;
    // The output process owns on-air cameras, including other slots bound to the same device.
    if let (Some(live), Some(device)) = (live_id, input["cameraSource"]["deviceName"].as_str()) {
        if workspace["videoInputs"]
            .as_array()?
            .iter()
            .any(|slot| slot["id"] == live && slot["cameraSource"]["deviceName"] == device)
        {
            return None;
        }
    }
    let mut input_slide = crate::video_input::scene(
        std::slice::from_ref(input),
        Some(id),
        None,
        None,
        width,
        height,
    )
    .ok()??;
    if !action["details"].is_null() {
        crate::video_input::apply_action_settings(&mut input_slide, &action["details"]).ok()?;
    }
    Some(input_slide)
}

pub(crate) fn preview_asset(workspace: &impl crate::WorkspaceRead, slide: &Value) -> Option<Value> {
    let lookup = |id: &str| {
        workspace["media"].as_array()?.iter().find(|asset| {
            (asset["id"] == id || asset["sourceId"] == id)
                && matches!(asset["type"].as_str(), Some("image" | "video"))
                && asset["missing"] != true
        })
    };
    let (asset, details) = if let Some(id) = slide["mediaBackgroundId"]
        .as_str()
        .filter(|id| !id.is_empty())
    {
        (
            crate::output_scene::slide_media_asset(slide, lookup(id)?),
            &Value::Null,
        )
    } else {
        let (asset, details) = slide["actions"]
            .as_array()?
            .iter()
            .rev()
            .filter(|action| action["type"] == "media" && action["enabled"] != false)
            .find_map(|action| Some((lookup(action["targetId"].as_str()?)?, &action["details"])))?;
        (
            crate::output_scene::media_action_asset(details, asset),
            details,
        )
    };
    let asset = &*asset;
    let behavior = details["backgroundBehavior"].as_str();
    let scale = details["backgroundScale"].as_str();
    let mut fields = json!({
        "backgroundMediaType":asset["type"],
        "backgroundMediaTransform":crate::output_scene::media_transform(asset),
        "backgroundBehavior":behavior.or(asset["backgroundBehavior"].as_str()).unwrap_or("foreground"),
        "backgroundScale":scale.or_else(|| crate::output_scene::asset_scale(asset)).unwrap_or("fit"),
        "backgroundMediaPath":asset["sourcePath"].as_str().filter(|p|!p.is_empty()).or_else(||asset["sourceUrl"].as_str())?,
        "backgroundMediaUrl":asset["sourceUrl"],
        "backgroundMediaHardwareDecoding":asset["mediaHardwareDecoding"],
        "backgroundBrightness":asset["mediaBrightness"],
        "backgroundContrast":asset["mediaContrast"],
        "backgroundDesaturate":asset["mediaDesaturate"],
        "backgroundHue":asset["mediaHue"],
        "backgroundSaturation":asset["mediaSaturation"],
    });
    if let Some(effects) = details["mediaEffects"]
        .as_array()
        .or_else(|| asset["mediaEffects"].as_array())
    {
        fields["backgroundEffects"] = json!(effects);
    }
    Some(fields)
}

/// A still of one slide for editors, over black, with videos paused at their first frame.
/// Waits briefly for decoders so video media appears in the still.
pub fn render_slide_still(
    slide: &Value,
    width: usize,
    height: usize,
) -> Result<NativeFrame, String> {
    render_slide_still_over(slide, &json!({}), width, height)
}

/// A still of a stage layout over sample slide text, for layout pickers. Screen previews are left empty.
pub fn render_stage_layout_still(
    slide: &Value,
    width: usize,
    height: usize,
) -> Result<NativeFrame, String> {
    let mut content = stage_preview_content(slide, Value::Null)?;
    fill_stage_samples(&mut content);
    render_scene_still(&content, width, height)
}

/// A still whose linked text and slide images follow the live state, as on the editor canvas. Without
/// `background` scene fields the slide is a stage layout. `dynamic_media` asks for a refresh of its clocks.
pub fn render_linked_still(
    slide: &Value,
    background: Option<&Value>,
    snapshot: &Value,
    width: usize,
    height: usize,
) -> Result<NativeFrame, String> {
    let context = crate::output_scene::build_still_context(snapshot, slide)?;
    // A still opens its decoders again each time, so clocks over video follow only the live state.
    let refresh = content_has_dynamic_linked_text(slide)
        && ![slide, &context["stageSceneResources"]]
            .into_iter()
            .chain(background)
            .any(content_has_video);
    let content = match background {
        Some(background) => {
            let mut content = slide_still_content(slide, background)?;
            content["linkedTextContext"] = context;
            content
        }
        None => {
            let mut content = stage_preview_content(slide, context)?;
            fill_stage_samples(&mut content);
            content
        }
    };
    let wait = if refresh {
        std::time::Duration::ZERO
    } else {
        STILL_WAIT
    };
    let mut frame =
        StillRenderer::with_idle(|renderer| renderer.scene_within(&content, width, height, wait))?;
    frame.dynamic_media = refresh;
    Ok(frame)
}

/// Whether a slide shows text, colors, images, or objects that depend on the live state.
pub fn content_uses_live_state(value: &Value) -> bool {
    match value {
        Value::Object(object) => {
            let field = |key: &str| object.get(key).and_then(Value::as_str);
            (object.get("linkedTextEnabled") != Some(&json!(false))
                && field("linkedTextSource")
                    .is_some_and(|source| !matches!(source, "" | "None" | "Object")))
                || object.get("visibilityLink").is_some_and(Value::is_object)
                || matches!(
                    field("fillType"),
                    Some(
                        "group-color"
                            | "label-color"
                            | "chord-chart"
                            | "current-slide-image"
                            | "next-slide-image"
                    )
                )
                || object.values().any(content_uses_live_state)
        }
        Value::Array(values) => values.iter().any(content_uses_live_state),
        _ => false,
    }
}

pub(crate) fn sample_stage_resources(slides: &Value) -> Result<Value, String> {
    native_stage_previews::sample_registry(slides)
}

/// Shows slide images and media countdowns in the stage editor while nothing is live or playing.
pub(super) fn fill_stage_samples(content: &mut Value) {
    let context = &mut content["linkedTextContext"];
    for (key, text) in [
        ("currentSlide", "Current Slide Text"),
        ("nextSlide", "Next Slide Text"),
    ] {
        let resource = &mut context["stageSceneResources"][key];
        if resource.is_null() {
            *resource = json!({"width":1920,"height":1080,"scene":{
                "backgroundCss":"#000000",
                "text":text,
                "presentationThemeSlide":{"id":"sample","width":1920,"height":1080,"layers":[{
                    "id":"sample-text","name":"Text","type":"Text","text":text,
                    "bounds":{"x":0,"y":0,"width":1920,"height":1080},
                    "textStyle":{"fontFamily":"Arial","fontSize":160,"textColor":"#ffffff","textHorizontalAlign":"center","textVerticalAlign":"middle"}
                }]}
            }});
        }
    }
    let playback = json!({
        "status":"paused","currentTime":0,"duration":300,
        "markers":[{"timeSeconds":0},{"timeSeconds":60}]
    });
    for path in [
        "/videoCountdowns/presentation",
        "/videoCountdowns/announcements",
    ] {
        if let Some(source) = context.pointer_mut(path).filter(|source| source.is_null()) {
            *source = playback.clone();
        }
    }
    if context["audioCountdown"].is_null() {
        context["audioCountdown"] = playback;
    }
}

/// How long a still waits for the decoders of its videos.
const STILL_WAIT: std::time::Duration = std::time::Duration::from_millis(1000);

pub use crate::test_pattern::anchor_pattern_motion;

/// Render one silent sample without waiting for animated scenes to settle.
pub fn render_pattern_preview(
    pattern: &Value,
    label: &str,
    width: usize,
    height: usize,
    animate: bool,
) -> Result<NativeFrame, String> {
    let seconds = if animate {
        crate::test_pattern::clock_seconds()
    } else {
        0.25
    };
    let pixels = crate::test_pattern::render(
        pattern,
        width,
        height,
        seconds,
        label,
        &mut NativeRenderRuntime::new_static_preview(),
    )?;
    Ok(NativeFrame {
        width,
        height,
        pixels,
        dynamic_media: animate && crate::test_pattern::is_animated(pattern),
    })
}

pub fn render_mask_still(
    slide: &Value,
    width: usize,
    height: usize,
) -> Result<NativeFrame, String> {
    render_scene_still(&mask_preview_content(slide), width, height)
}

fn mask_preview_content(slide: &Value) -> Value {
    json!({"backgroundCss":"transparent","maskSlide":slide})
}

pub(super) fn stage_preview_content(slide: &Value, mut context: Value) -> Result<Value, String> {
    if !context.is_object() {
        context = json!({"stageSceneResources":native_stage_previews::sample_registry(slide)?});
    }
    if context.get("captureStatus").is_none() {
        context["captureStatus"] = json!({"active":false});
    }
    if context.get("chordChartPath").is_none() {
        context["chordChartPath"] = Value::Null;
    }
    for (key, text) in [
        ("slide", "Current Slide Text"),
        ("nextSlide", "Next Slide Text"),
        ("nextArrangementSlide", "Next Slide Text"),
    ] {
        if context[key].is_null() {
            context[key] = json!({"content":text,"label":"Verse 1","notes":"","groupColor":"#2563eb","labelColor":"#2563eb"});
        }
    }
    let background = if slide["backgroundEnabled"] == false {
        "transparent".into()
    } else {
        slide
            .get("background")
            .and_then(background_css)
            .unwrap_or_else(|| "#000000".into())
    };
    Ok(json!({"backgroundCss":background,"stageSlide":slide,"linkedTextContext":context}))
}

/// Memory bound for bitmaps rendered for the UI (previews and stills): 128 MiB of RGBA per frame. Callers request
/// device-pixel sizes, so this is far above a 4K frame and only stops a runaway request.
pub const MAX_FRAME_EDGE: u64 = 8_192;
pub const MAX_FRAME_PIXELS: u64 = 33_554_432;

pub fn frame_dimensions_allowed(width: u64, height: u64) -> bool {
    (1..=MAX_FRAME_EDGE).contains(&width)
        && (1..=MAX_FRAME_EDGE).contains(&height)
        && width * height <= MAX_FRAME_PIXELS
}

/// Like [`render_slide_still`], over `background` scene fields such as `backgroundMediaType` and `backgroundMediaPath`.
pub fn render_slide_still_over(
    slide: &Value,
    background: &Value,
    width: usize,
    height: usize,
) -> Result<NativeFrame, String> {
    StillRenderer::with_idle(|renderer| renderer.slide_over(slide, background, width, height))
}

/// A frozen complete scene, including background-only cue previews.
pub fn render_scene_still(
    content: &Value,
    width: usize,
    height: usize,
) -> Result<NativeFrame, String> {
    StillRenderer::with_idle(|renderer| renderer.scene(content, width, height))
}

fn slide_still_content(slide: &Value, background: &Value) -> Result<Value, String> {
    if !slide.is_object() {
        return Err("Slide stills require a slide object.".into());
    }
    let mut content = json!({ "backgroundCss": "#000000", "presentationThemeSlide": slide });
    // A still represents the whole slide, including objects that build in later.
    content["presentationThemeSlide"]["ignoreBuilds"] = json!(true);
    if let Some(fields) = background.as_object() {
        content
            .as_object_mut()
            .ok_or("Slide still content must be an object.")?
            .extend(fields.clone());
    }
    if let Some(text) = slide.get("content") {
        content["text"] = text.clone();
    }
    Ok(content)
}

/// Renders a series of stills with one image cache, so media shared by the stills is decoded once.
pub struct StillRenderer {
    compositor: NativeCompositor,
}

impl Default for StillRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl StillRenderer {
    pub fn new() -> Self {
        let mut compositor = NativeCompositor::new_static_preview();
        compositor.renderer.still = true;
        Self { compositor }
    }

    /// Runs `render` with the fonts and decoded images of an earlier still, and nothing else of it.
    fn with_idle<T>(render: impl FnOnce(&mut Self) -> T) -> T {
        type Idle = (NativeRenderRuntime, VecDeque<CachedBackgroundImage>);
        static IDLE: Mutex<Vec<Idle>> = Mutex::new(Vec::new());
        const MAX_IDLE: usize = 2;
        let idle = IDLE.lock().ok().and_then(|mut idle| idle.pop());
        let mut still = match idle {
            Some((renderer, background_image_cache)) => {
                let mut compositor = NativeCompositor::with_renderer(renderer);
                compositor.background_image_cache = background_image_cache;
                Self { compositor }
            }
            None => Self::new(),
        };
        let result = render(&mut still);
        let NativeCompositor {
            mut renderer,
            background_image_cache,
            ..
        } = still.compositor;
        renderer.finish_still();
        if let Ok(mut idle) = IDLE.lock() {
            if idle.len() < MAX_IDLE {
                idle.push((renderer, background_image_cache));
            }
        }
        result
    }

    /// See [`render_slide_still_over`].
    pub fn slide_over(
        &mut self,
        slide: &Value,
        background: &Value,
        width: usize,
        height: usize,
    ) -> Result<NativeFrame, String> {
        if !frame_dimensions_allowed(width as u64, height as u64) {
            return Err(format!(
            "Slide stills must be between 1 and {MAX_FRAME_EDGE} pixels on each side and contain at most {MAX_FRAME_PIXELS} pixels."
        ));
        }
        self.scene(&slide_still_content(slide, background)?, width, height)
    }

    /// See [`render_scene_still`].
    pub fn scene(
        &mut self,
        content: &Value,
        width: usize,
        height: usize,
    ) -> Result<NativeFrame, String> {
        self.scene_within(content, width, height, STILL_WAIT)
    }

    fn scene_within(
        &mut self,
        content: &Value,
        width: usize,
        height: usize,
        wait: std::time::Duration,
    ) -> Result<NativeFrame, String> {
        if !content.is_object() || !frame_dimensions_allowed(width as u64, height as u64) {
            return Err("A scene still requires an object and valid preview dimensions.".into());
        }
        let mut content = content.clone();
        native_stage_previews::freeze_video_playback(&mut content);
        let compositor = &mut self.compositor;
        if content["videoInputSlide"].is_object() {
            compositor.renderer.camera_preview = Some(crate::CameraPreview::default());
        }
        let deadline = Instant::now() + wait;
        loop {
            let frame =
                compositor.try_render_preview_for("slide-still", &content, width, height)?;
            if !frame.dynamic_media
                || (content["videoInputSlide"].is_object()
                    && !compositor.renderer.first_frame_pending())
                || Instant::now() >= deadline
            {
                return Ok(frame);
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
}

pub fn validate_object_links(content: &Value) -> Result<(), String> {
    validate_object_links_in_context(content, content.get("linkedTextContext"))
}

fn validate_object_links_in_context(
    content: &Value,
    context: Option<&Value>,
) -> Result<(), String> {
    if let Some(object) = content.as_object() {
        // Every field these three checks read starts with "media", "propMedia" or "text". One pass
        // over the keys skips them for the many objects that have none, which saves startup time.
        let (media, text) = object.keys().fold((false, false), |(media, text), key| {
            (
                media || key.starts_with("media") || key == "propMedia",
                text || key.starts_with("text"),
            )
        });
        if media {
            validate_object_color_effects(object)?;
            native_fill_playback::validate(object)?;
        }
        if text {
            crate::native_text_layout::validate_paragraph_style(object)?;
        }
        if object.get("fillType").and_then(Value::as_str) == Some("web") {
            if let Some(url) = object.get("webUrl") {
                crate::web_capture::page_url(
                    url.as_str().ok_or("Web fill webUrl must be a string.")?,
                )?;
            }
        }
        let context = object.get("linkedTextContext").or(context);
        if let Some(color) = object.get("labelColor") {
            if color.as_str().and_then(parse_color).is_none() {
                return Err("Slide labelColor must be a valid native color string.".into());
            }
        }
        if object.get("layers").is_some_and(Value::is_array) {
            native_object_links::validate(object)?;
            if let Some(context) = context {
                let slide = SceneSlide::from_value(content)?;
                for layer in object
                    .get("layers")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_object)
                {
                    // Authored capture colors are checked above; live status is attached at native projection.
                    if layer.get("fillType").and_then(Value::as_str) == Some("capture-status-color")
                        && context.get("captureStatus").is_none()
                    {
                        continue;
                    }
                    native_object_links::resolve(&slide, layer, context, "", false)?;
                }
            }
        }
        for (key, value) in object {
            if key != "textParagraphStyles" {
                validate_object_links_in_context(value, context)?;
            }
        }
    } else if let Some(values) = content.as_array() {
        for value in values {
            validate_object_links_in_context(value, context)?;
        }
    }
    Ok(())
}
use crate::native_media::{prefetch_content, resolve_media_path};
pub use native_linked_text::content_has_dynamic_linked_text;
pub(crate) use native_linked_text::format_ccli_text;
use native_linked_text::resolve_linked_text;
pub(crate) use native_linked_text::{
    apply_capitalization, apply_line_transform, transform_text_runs,
};

/// Binary framing used by the raw WebView transport.
///
/// The packet is intentionally self-describing so the renderer can reject a
/// truncated, incorrectly-sized, or future-format frame before touching a
/// canvas. The payload is tightly packed RGBA8 (not BGRA8, which is the
/// compositor's internal/NDI representation).
pub const RAW_FRAME_HEADER_BYTES: usize = 24;
const RAW_FRAME_MAGIC: &[u8; 4] = b"PORF";
const RAW_FRAME_VERSION: u8 = 1;
const RAW_FRAME_RGBA8: u8 = 1;
const RAW_FRAME_FLAG_DYNAMIC: u8 = 1;

/// The rendered native output frame. Pixels are BGRA8, matching the NDI v2 ABI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeFrame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    pub dynamic_media: bool,
}

#[derive(Clone, Copy)]
pub enum CanvasRenderKind {
    Presentation,
    Stage,
    Mask,
    Ccli,
}

/// One independently cached visual plane for the native GPU compositor.
/// Pixels use straight-alpha BGRA8; transparent pixels remain zero so layers
/// can be blended in scene order on the GPU.
#[derive(Debug, Clone)]
pub struct NativeLayerFrame {
    pub id: String,
    pub visual_key: u64,
    /// The rows of `bounds` only, so a line of text does not hold a whole canvas.
    pub pixels: Arc<Vec<u8>>,
    /// Tight alpha bounds for overlay planes; replacement planes cover the
    /// full target. Cached with the pixels so consumers do not rescan frames.
    pub bounds: Option<NativeLayerBounds>,
    pub dynamic_media: bool,
    pub replace: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeLayerBounds {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl NativeLayerFrame {
    /// The part of the canvas inside `area`, transparent where the layer has no pixels.
    fn canvas_region(&self, area: NativeLayerBounds) -> Vec<u8> {
        if self.bounds == Some(area) {
            return self.pixels.as_ref().clone();
        }
        let mut region = vec![0; area.width * area.height * 4];
        let Some(bounds) = self.bounds else {
            return region;
        };
        let left = bounds.x.max(area.x);
        let right = (bounds.x + bounds.width).min(area.x + area.width);
        if left >= right {
            return region;
        }
        let row_bytes = (right - left) * 4;
        for y in bounds.y.max(area.y)..(bounds.y + bounds.height).min(area.y + area.height) {
            let source = ((y - bounds.y) * bounds.width + left - bounds.x) * 4;
            let target = ((y - area.y) * area.width + left - area.x) * 4;
            region[target..target + row_bytes]
                .copy_from_slice(&self.pixels[source..source + row_bytes]);
        }
        region
    }
}

/// Keep only the part of a rendered canvas that its layer shows.
fn trim_canvas(
    pixels: Vec<u8>,
    width: usize,
    height: usize,
    replace: bool,
) -> (Arc<Vec<u8>>, Option<NativeLayerBounds>) {
    let bounds = layer_pixel_bounds(&pixels, width, height, replace);
    let pixels = match bounds {
        Some(bounds) if (bounds.width, bounds.height) == (width, height) => pixels,
        Some(bounds) => native_object_effects::crop(&pixels, width, bounds),
        None => Vec::new(),
    };
    (Arc::new(pixels), bounds)
}

pub struct CanvasRaster {
    pub frames: Vec<NativeFrame>,
    pub dependent: bool,
    pub dynamic: bool,
    pub selected_pixels: Option<NativeLayerBounds>,
    pub text_layout: CanvasTextLayout,
}

pub use crate::native_render::{CanvasCaret, CanvasTextLayout, NotesRenderer};

#[derive(Debug, Clone)]
pub struct NativeLayeredFrame {
    pub width: usize,
    pub height: usize,
    pub layers: Vec<NativeLayerFrame>,
    pub dynamic_media: bool,
}

impl NativeLayeredFrame {
    /// Whether both frames hold the very same layer pixels, so nothing has to be drawn again.
    pub(crate) fn shows_same_picture(&self, other: &Self) -> bool {
        (self.width, self.height, self.layers.len())
            == (other.width, other.height, other.layers.len())
            && self.layers.iter().zip(&other.layers).all(|(a, b)| {
                Arc::ptr_eq(&a.pixels, &b.pixels) && a.bounds == b.bounds && a.replace == b.replace
            })
    }

    /// Flatten layered output for consumers such as the in-app preview that
    /// still require one transport image. Rasterization remains incremental;
    /// this final blend only touches the preview-sized buffers.
    pub fn flatten(&self) -> NativeFrame {
        let mut pixels = vec![0; self.width.saturating_mul(self.height).saturating_mul(4)];
        for layer in &self.layers {
            if layer.replace {
                pixels.copy_from_slice(layer.pixels.as_slice());
                continue;
            }
            let Some(bounds) = layer.bounds else {
                continue;
            };
            let right = bounds.x.saturating_add(bounds.width).min(self.width);
            let bottom = bounds.y.saturating_add(bounds.height).min(self.height);
            for y in bounds.y.min(bottom)..bottom {
                let row_start = (y * self.width + bounds.x.min(right)) * 4;
                let row = row_start..row_start + (right - bounds.x.min(right)) * 4;
                let source_start = (y - bounds.y) * bounds.width * 4;
                let source_row = &layer.pixels[source_start..source_start + row.len()];
                if source_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[3] == 255)
                {
                    pixels[row].copy_from_slice(source_row);
                    continue;
                }
                if pixels[row.clone()]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[3] == 255)
                {
                    blend_row_over_opaque(&mut pixels[row], source_row);
                    continue;
                }
                for (x, source) in (bounds.x..right).zip(source_row.as_chunks::<4>().0) {
                    if source[3] == 0 {
                        continue;
                    }
                    let offset = (y * self.width + x) * 4;
                    if pixels[offset + 3] == 0 {
                        pixels[offset..offset + 4].copy_from_slice(source);
                        continue;
                    }
                    blend_pixel(&mut pixels, self.width, x, y, *source, 1.0);
                }
            }
        }
        NativeFrame {
            width: self.width,
            height: self.height,
            pixels,
            dynamic_media: self.dynamic_media,
        }
    }
}

impl NativeFrame {
    /// Cuts away the empty space that a fitted picture leaves in its frame. `picture_size` is only read for a picture
    /// with transparency of its own, whose clear edges belong to it.
    pub(crate) fn trim_to_picture(
        self,
        item: &Value,
        picture_size: impl FnOnce() -> Result<(u32, u32), String>,
    ) -> Result<Self, String> {
        let alpha = |x: usize, y: usize| self.pixels[(y * self.width + x) * 4 + 3];
        let (mut left, mut top, mut right, mut bottom) = (self.width, self.height, 0, 0);
        for y in 0..self.height {
            let Some(first) = (0..self.width).find(|x| alpha(*x, y) > 0) else {
                continue;
            };
            let last = (first..self.width).rfind(|x| alpha(*x, y) > 0);
            left = left.min(first);
            right = right.max(last.unwrap_or(first) + 1);
            top = top.min(y);
            bottom = y + 1;
        }
        let opaque = (top..bottom).all(|y| (left..right).all(|x| alpha(x, y) == 255));
        if matches!(item["type"].as_str(), Some("Image" | "image")) && !(opaque && left < right) {
            let scale = crate::output_scene::asset_scale(item).unwrap_or("fit");
            let rotation = json_number(item.get("mediaRotation")).map_or(0., normalize_degrees);
            if scale != "fit" || rotation % 90. != 0. {
                return Ok(self);
            }
            let (mut width, mut height) = picture_size()?;
            if rotation % 180. != 0. {
                (width, height) = (height, width);
            }
            let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
            let factor = (self.width as f64 / width).min(self.height as f64 / height);
            let alignment = item["mediaAlignment"].as_str().unwrap_or("Middle Center");
            let place = |length: f64, target: usize, vertical| {
                let length = fitted_side(length * factor, target);
                let start = (target - length) as f64 * alignment_factor(alignment, vertical);
                let start = start.round() as usize;
                (start, start + length)
            };
            (left, right) = place(width, self.width, false);
            (top, bottom) = place(height, self.height, true);
        }
        if left >= right || (left, top, right, bottom) == (0, 0, self.width, self.height) {
            return Ok(self);
        }
        let pixels = (top..bottom)
            .flat_map(|y| &self.pixels[(y * self.width + left) * 4..(y * self.width + right) * 4])
            .copied()
            .collect();
        Ok(Self {
            width: right - left,
            height: bottom - top,
            pixels,
            dynamic_media: self.dynamic_media,
        })
    }

    /// Filter the whole pixel footprint so thin strokes survive fractional reductions.
    pub fn preview_thumbnail(self, width: u32, height: u32) -> Result<Self, String> {
        use pic_scale::{
            ImageStore, ImageStoreMut, ImageStoreScaling, ResamplingFunction, ScalingOptions,
            ThreadingPolicy,
        };

        if !frame_dimensions_allowed(width.into(), height.into()) {
            return Err("Invalid preview frame dimensions.".into());
        }
        let (width, height) = (width as usize, height as usize);
        if (width, height) == (self.width, self.height) {
            return Ok(self);
        }
        let source = ImageStore::<u8, 4>::from_slice(&self.pixels, self.width, self.height)
            .map_err(|error| error.to_string())?;
        let mut pixels = vec![0; width * height * 4];
        let mut target = ImageStoreMut::from_slice(&mut pixels, width, height)
            .map_err(|error| error.to_string())?;
        source
            .scale(
                &mut target,
                ScalingOptions {
                    resampling_function: ResamplingFunction::Lanczos2,
                    premultiply_alpha: true,
                    threading_policy: ThreadingPolicy::Single,
                },
            )
            .map_err(|error| error.to_string())?;
        Ok(Self {
            width,
            height,
            pixels,
            dynamic_media: self.dynamic_media,
        })
    }

    /// Encode the BGRA framebuffer for transport to a Tauri WebView.
    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        let mut rgba = self.pixels.clone();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let width = u32::try_from(self.width)
            .map_err(|_| "Native frame width exceeds the PNG limit.".to_string())?;
        let height = u32::try_from(self.height)
            .map_err(|_| "Native frame height exceeds the PNG limit.".to_string())?;
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&rgba, width, height, ExtendedColorType::Rgba8)
            .map_err(|error| format!("Native frame PNG encoding failed: {error}"))?;
        Ok(png)
    }

    /// Pack the frame as a header plus tightly packed RGBA8 pixels.
    ///
    /// This avoids the per-frame PNG encode/decode work for WebView output.
    /// The conversion is performed here because the compositor owns BGRA8
    /// pixels for the NDI ABI while Canvas ImageData consumes RGBA8.
    pub fn encode_raw_rgba(&self) -> Result<Vec<u8>, String> {
        let width = u32::try_from(self.width)
            .map_err(|_| "Native frame width exceeds the raw transport limit.".to_string())?;
        let height = u32::try_from(self.height)
            .map_err(|_| "Native frame height exceeds the raw transport limit.".to_string())?;
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| "Native frame stride exceeds the raw transport limit.".to_string())?;
        let payload_bytes = usize::try_from(stride)
            .ok()
            .and_then(|row_bytes| row_bytes.checked_mul(self.height))
            .ok_or_else(|| "Native frame payload exceeds the raw transport limit.".to_string())?;
        if self.pixels.len() != payload_bytes {
            return Err(format!(
                "Native frame has {} bytes; expected {payload_bytes} for {width}x{height} RGBA.",
                self.pixels.len()
            ));
        }
        let payload_bytes_u32 = u32::try_from(payload_bytes)
            .map_err(|_| "Native frame payload exceeds the raw transport limit.".to_string())?;

        let mut packet = Vec::with_capacity(RAW_FRAME_HEADER_BYTES + payload_bytes);
        packet.extend_from_slice(RAW_FRAME_MAGIC);
        packet.push(RAW_FRAME_VERSION);
        packet.push(RAW_FRAME_RGBA8);
        packet.push(if self.dynamic_media {
            RAW_FRAME_FLAG_DYNAMIC
        } else {
            0
        });
        packet.push(0);
        packet.extend_from_slice(&width.to_le_bytes());
        packet.extend_from_slice(&height.to_le_bytes());
        packet.extend_from_slice(&stride.to_le_bytes());
        packet.extend_from_slice(&payload_bytes_u32.to_le_bytes());
        for pixel in self.pixels.as_chunks::<4>().0 {
            packet.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        Ok(packet)
    }
}

/// Shared native scene compositor used by NDI and future native output surfaces.
pub struct NativeCompositor {
    renderer: NativeRenderRuntime,
    background_image_cache: VecDeque<CachedBackgroundImage>,
    layer_cache: NativeLayerCache,
    stage_preview_renderers: HashMap<String, NativeRenderRuntime>,
    layer_transitions: HashMap<(String, TransitionLayer), LayerTransitionState>,
    media_selections: HashMap<String, (Value, bool)>,
    look_transitions: HashMap<String, LookTransitionState>,
    corrected_frames: HashMap<String, CorrectedFrame>,
    fill_clocks: HashMap<String, native_fill_playback::FillClock>,
    object_build_transitions: native_object_builds::ObjectBuildTransitions,
}

/// The last corrected picture of one output and what it was made from.
struct CorrectedFrame {
    source: NativeLayeredFrame,
    viewport: Option<crate::output_canvas::CanvasViewport>,
    correction: crate::projector_correction::ProjectorCorrection,
    frame: NativeLayeredFrame,
}

/// Per-output history of one layer, used to transition from what it showed before.
#[derive(Default)]
struct LayerTransitionState {
    size: (usize, usize),
    key: Value,
    spec: Option<native_transitions::TransitionSpec>,
    /// The prop layer's transition per shown prop.
    transitions: Value,
    layers: Vec<NativeLayerFrame>,
    displayed: Option<Arc<Vec<u8>>>,
    active: Option<native_transitions::ActiveTransition>,
    video: Option<(Value, Instant)>,
    fading_video: Option<FadingVideo>,
    replace: bool,
    includes_media: bool,
    pending_take: Option<(Value, Instant)>,
    /// The highest stacking rank the layer last occupied.
    rank: u8,
}

struct FadingVideo {
    source: (Value, Instant),
    layers: Vec<NativeLayerFrame>,
    interrupted: Option<(native_transitions::ActiveTransition, f64)>,
}

/// Per-output history of the whole frame, so an applied Audience Look can fade from the frame before it.
#[derive(Default)]
struct LookTransitionState {
    token: Value,
    layers: Vec<NativeLayerFrame>,
    displayed: Option<Arc<Vec<u8>>>,
    active: Option<native_transitions::ActiveTransition>,
}

type NativeLayerCacheKey = (String, String, u64, usize, usize);
type NativeLayerCache = HashMap<NativeLayerCacheKey, CachedLayerPixels>;

#[derive(Clone)]
struct CachedLayerPixels {
    pixels: Arc<Vec<u8>>,
    bounds: Option<NativeLayerBounds>,
    /// The video picture shown and the key its layer got, for a layer that stays dynamic.
    video: Option<(Arc<DynamicImage>, u64)>,
    /// Whether the frame being composed shows this layer.
    used: bool,
}

struct CachedBackgroundImage {
    transform: Option<serde_json::Map<String, Value>>,
    effects: Vec<crate::native_media_effects::ResolvedEffect>,
    colors: ColorAdjustment,
    source_image: Arc<DynamicImage>,
    width: usize,
    height: usize,
    scale: String,
    layers: Vec<RenderedBackgroundLayer>,
}

impl CachedBackgroundImage {
    fn bytes(&self) -> usize {
        self.source_image.as_bytes().len().saturating_add(
            self.layers
                .iter()
                .map(|layer| layer.pixels.len())
                .sum::<usize>(),
        )
    }
}

struct RenderedBackgroundLayer {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
    opaque: bool,
    left: isize,
    top: isize,
}

static NATIVE_OUTPUT_CLOCK: OnceLock<Instant> = OnceLock::new();
static NATIVE_SCROLL_EPOCHS: OnceLock<Mutex<HashMap<String, ScrollEpoch>>> = OnceLock::new();
const MAX_NATIVE_SCROLL_EPOCHS: usize = 256;

#[derive(Debug, Clone, Copy)]
struct ScrollEpoch {
    started_at: f64,
    last_used_at: f64,
}

impl NativeCompositor {
    /// Editor pixels use the output renderer, including its backdrop dependency classification.
    /// The layer cache already exposes the three gesture planes without re-rendering filtered copies.
    pub fn render_canvas(
        &mut self,
        slide: &Value,
        snapshot: Option<&Value>,
        workspace: &impl crate::WorkspaceRead,
        (width, height): (usize, usize),
        active: Option<(usize, bool)>,
        kind: CanvasRenderKind,
    ) -> Result<CanvasRaster, String> {
        if !frame_dimensions_allowed(width as u64, height as u64) {
            return Err("Invalid canvas raster size.".into());
        }
        let mut slide = slide.clone();
        slide["ignoreBuilds"] = json!(true);
        let parsed = parse_scene_slide(&slide)?;
        let selection = active
            .map(|(index, editing_text)| {
                parsed
                    .layers
                    .iter()
                    .position(|layer| layer.source_index == index)
                    .map(|index| (index, editing_text))
                    .ok_or_else(|| "The active canvas layer is not visible.".to_string())
            })
            .transpose()?;
        let active = selection.map(|(index, _)| index);
        let dependent = active.is_some_and(|index| {
            parsed
                .layers
                .iter()
                .skip(index)
                .any(|layer| scene_layer_uses_backdrop(&parsed, layer))
        });
        let mut content = match kind {
            CanvasRenderKind::Stage => match snapshot {
                Some(snapshot) => crate::output_scene::build_stage_editor_scene(snapshot, &slide)?,
                None => {
                    let mut content = stage_preview_content(&slide, Value::Null)?;
                    fill_stage_samples(&mut content);
                    content
                }
            },
            CanvasRenderKind::Mask => mask_preview_content(&slide),
            CanvasRenderKind::Presentation | CanvasRenderKind::Ccli => {
                let mut context = Value::Null;
                if let Some(snapshot) = snapshot {
                    let scenes = crate::output_scene::build_output_scene_state(snapshot)?;
                    if let Some(scene) = scenes.values().next() {
                        context = scene["linkedTextContext"].clone();
                    }
                }
                let mut content =
                    json!({"backgroundCss":"transparent","presentationThemeSlide":slide});
                if let Some(text) = slide.get("content") {
                    content["text"] = text.clone();
                }
                if matches!(kind, CanvasRenderKind::Ccli) {
                    context["ccliTemplatePreview"] = json!(true);
                } else if let Some(Value::Object(fields)) = slide_preview_media(
                    workspace,
                    &slide,
                    snapshot.and_then(|state| state["liveVideoInputId"].as_str()),
                ) {
                    content
                        .as_object_mut()
                        .ok_or("Canvas scene must be an object.")?
                        .extend(fields);
                }
                if !context.is_null() {
                    content["linkedTextContext"] = context;
                }
                content
            }
        };
        native_stage_previews::freeze_video_playback(&mut content);
        if let Some((index, true)) = selection {
            self.renderer.canvas_text_layer = parsed.layers[index]
                .source
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let id = match kind {
                CanvasRenderKind::Stage => format!("stage-layer-{index}"),
                CanvasRenderKind::Mask => format!("mask-layer-{index}"),
                _ => format!("theme-layer-{index}"),
            };
            self.layer_cache
                .retain(|(namespace, layer, _, _, _), _| namespace != "canvas" || layer != &id);
        }
        let frame = self.try_render_layered_for("canvas", &content, width, height);
        self.renderer.canvas_text_layer = None;
        let text_layout = std::mem::take(&mut self.renderer.canvas_text_layout);
        let frame = frame?;
        let dynamic = frame.dynamic_media;
        let Some(active) = active.filter(|_| !dependent) else {
            return Ok(CanvasRaster {
                frames: vec![frame.flatten()],
                dependent,
                dynamic,
                selected_pixels: None,
                text_layout,
            });
        };
        let mut planes = [Vec::new(), Vec::new(), Vec::new()];
        let mut selected_pixels = None;
        for layer in frame.layers {
            let index = layer
                .id
                .strip_prefix(match kind {
                    CanvasRenderKind::Stage => "stage-layer-",
                    CanvasRenderKind::Mask => "mask-layer-",
                    CanvasRenderKind::Presentation | CanvasRenderKind::Ccli => "theme-layer-",
                })
                .and_then(|id| id.parse::<usize>().ok());
            let plane = match index {
                Some(index) if index == active => {
                    selected_pixels = layer.bounds.filter(|_| !layer.replace);
                    1
                }
                Some(index) if index > active => 2,
                None if layer.id.starts_with("video-input-")
                    && content["videoInputSlide"]["videoInputBehavior"] == "foreground" =>
                {
                    2
                }
                _ => 0,
            };
            planes[plane].push(layer);
        }
        Ok(CanvasRaster {
            frames: planes
                .into_iter()
                .map(|layers| {
                    NativeLayeredFrame {
                        width,
                        height,
                        layers,
                        dynamic_media: frame.dynamic_media,
                    }
                    .flatten()
                })
                .collect(),
            dependent: false,
            dynamic,
            selected_pixels,
            text_layout,
        })
    }

    pub fn new() -> Self {
        Self {
            renderer: NativeRenderRuntime::new(),
            background_image_cache: VecDeque::new(),
            layer_cache: HashMap::new(),
            stage_preview_renderers: HashMap::new(),
            layer_transitions: HashMap::new(),
            media_selections: HashMap::new(),
            look_transitions: HashMap::new(),
            corrected_frames: HashMap::new(),
            fill_clocks: HashMap::new(),
            object_build_transitions: native_object_builds::ObjectBuildTransitions::default(),
        }
    }

    pub fn new_preview() -> Self {
        Self::with_renderer(NativeRenderRuntime::new_with_video_max_size(None))
    }

    fn with_renderer(renderer: NativeRenderRuntime) -> Self {
        Self {
            renderer,
            background_image_cache: VecDeque::new(),
            layer_cache: HashMap::new(),
            stage_preview_renderers: HashMap::new(),
            layer_transitions: HashMap::new(),
            media_selections: HashMap::new(),
            look_transitions: HashMap::new(),
            corrected_frames: HashMap::new(),
            fill_clocks: HashMap::new(),
            object_build_transitions: native_object_builds::ObjectBuildTransitions::default(),
        }
    }

    /// A preview compositor that draws animated images at their first frame.
    pub fn new_static_preview() -> Self {
        Self::with_renderer(NativeRenderRuntime::new_static_preview())
    }

    pub fn try_render_preview_for(
        &mut self,
        namespace: &str,
        content: &Value,
        width: usize,
        height: usize,
    ) -> Result<NativeFrame, String> {
        self.try_render_timed_preview_for(
            namespace,
            content,
            width,
            height,
            std::time::Duration::ZERO,
        )
    }

    /// The program monitor can sample a queued frame due by its next paint.
    pub fn try_render_timed_preview_for(
        &mut self,
        namespace: &str,
        content: &Value,
        width: usize,
        height: usize,
        paint_delay: std::time::Duration,
    ) -> Result<NativeFrame, String> {
        self.renderer
            .set_preview_video_max_size((width as u32, height as u32), paint_delay);
        self.try_render_layered_for(namespace, content, width, height)
            .map(|frame| frame.flatten())
    }

    // Program and standby renders share a transport. A change of display
    // geometry must not discard the active decoder or reset its loop clock.
    pub(crate) fn set_program_video_size(&mut self, size: (u32, u32)) {
        self.renderer
            .set_preview_video_max_size(size, std::time::Duration::ZERO);
    }

    /// The next frame of this output appears without a transition.
    pub(crate) fn forget_transitions(&mut self, namespace: &str) {
        self.layer_transitions
            .retain(|(output, _), _| output != namespace);
        self.look_transitions.remove(namespace);
    }

    pub(crate) fn first_frame_pending(&self) -> bool {
        self.renderer.first_frame_pending()
    }

    pub fn set_video_max_size(&mut self, size: Option<(u32, u32)>) {
        self.renderer.set_video_max_size(size);
    }

    pub fn video_available(&self) -> bool {
        self.renderer.video_available()
    }

    pub fn video_error(&self) -> String {
        let error = self.renderer.video_error();
        if !error.is_empty() {
            return error;
        }
        self.stage_preview_renderers
            .values()
            .map(NativeRenderRuntime::video_error)
            .find(|error| !error.is_empty())
            .unwrap_or_default()
    }

    /// Render into a caller-owned BGRA frame buffer without reallocating it.
    pub fn render_into(
        &mut self,
        pixels: &mut [u8],
        width: usize,
        height: usize,
        content: &Value,
    ) -> Result<bool, String> {
        // Slide and layer transitions blend layer planes, which only the layered path separates.
        if content
            .get("keyFillSignal")
            .is_some_and(|value| !value.is_null())
            || content.get("slideTransition").is_some_and(Value::is_object)
            || content.get("slideEntryKey").is_some_and(Value::is_string)
            || self
                .layer_transitions
                .contains_key(&("render-into".into(), TransitionLayer::Slide))
            || content
                .get("layerTransitions")
                .is_some_and(Value::is_object)
            || content
                .get("objectBuildEntryKey")
                .and_then(Value::as_str)
                .is_some_and(|key| !key.trim().is_empty())
            || content
                .get("projectorCorrection")
                .is_some_and(|value| !value.is_null())
            || content
                .get("canvasViewport")
                .is_some_and(|value| !value.is_null())
        {
            let frame = self.try_render_layered_for("render-into", content, width, height)?;
            let flat = frame.flatten();
            if pixels.len() != flat.pixels.len() {
                return Err(format!(
                    "Native frame buffer has {} bytes; expected {} for {width}x{height} BGRA.",
                    pixels.len(),
                    flat.pixels.len()
                ));
            }
            pixels.copy_from_slice(&flat.pixels);
            return Ok(flat.dynamic_media);
        }
        if let Some(pattern) = content.get("testPattern").filter(|value| !value.is_null()) {
            let rendered = crate::test_pattern::render(
                pattern,
                width,
                height,
                crate::test_pattern::clock_seconds(),
                content
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                &mut self.renderer,
            )?;
            if pixels.len() != rendered.len() {
                return Err("Test pattern frame buffer size is invalid.".into());
            }
            pixels.copy_from_slice(&rendered);
            return Ok(crate::test_pattern::is_animated(pattern));
        }
        validate_object_links(content)?;
        validate_stage_previews(content)?;
        let timed = self.with_slide_fill_clocks("render-into", content);
        let content = timed.as_ref().unwrap_or(content);
        native_chart::prepare(content, &mut self.renderer)?;
        native_stage_previews::prepare(
            content,
            &mut self.stage_preview_renderers,
            &mut self.renderer,
        )?;
        let expected = width.saturating_mul(height).saturating_mul(4);
        if pixels.len() != expected {
            return Err(format!(
                "Native frame buffer has {} bytes; expected {expected} for {width}x{height} BGRA.",
                pixels.len()
            ));
        }
        // Remote images are downloaded by the bounded cache worker. This call
        // only schedules missing assets; rendering itself reads ready local
        // files and never performs network I/O.
        let media_download_pending = prefetch_content(content);
        let now = native_output_elapsed_seconds();
        let scroll_elapsed_seconds = if content_has_scrolling_text(content, 0.0) {
            let key = content
                .get("scrollContentKey")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| scroll_content_key_for_value(content));
            native_scroll_elapsed_seconds(&key, now)
        } else {
            now
        };
        let mut target = RenderTarget {
            pixels,
            width,
            height,
            dynamic_media: false,
            scroll_elapsed_seconds,
        };
        self.renderer.begin_frame();
        compose_frame(
            &mut target,
            content,
            &mut self.renderer,
            &mut self.background_image_cache,
        );
        self.renderer.end_frame();
        target.dynamic_media |= media_download_pending;
        Ok(target.dynamic_media)
    }

    pub fn try_render_layered_for(
        &mut self,
        namespace: &str,
        content: &Value,
        width: usize,
        height: usize,
    ) -> Result<NativeLayeredFrame, String> {
        self.renderer.output.clear();
        self.renderer.output.push_str(namespace);
        if let Some(value) = content
            .get("keyFillSignal")
            .filter(|value| !value.is_null())
        {
            let signal: crate::key_fill::KeyFillSignal = serde_json::from_value(value.clone())
                .map_err(|error| format!("Invalid key/fill signal: {error}"))?;
            let mut source = content.clone();
            source
                .as_object_mut()
                .ok_or("Key/fill scene must be an object.")?
                .remove("keyFillSignal");
            if content
                .get("projectorCorrection")
                .is_none_or(Value::is_null)
            {
                source["backgroundCss"] = Value::String("transparent".into());
            }
            let mut frame = self.try_render_layered_for(namespace, &source, width, height)?;
            frame.layers.retain(|layer| layer.id != "background-color");
            return Ok(apply_key_fill_signal(frame, signal));
        }
        let correction =
            crate::projector_correction::parse_optional(content.get("projectorCorrection"))?;
        if let Some(correction) = correction {
            let mut cropped = None;
            let source = if content
                .get("testPattern")
                .is_some_and(|value| !value.is_null())
            {
                self.try_render_layered_base_for(namespace, content, width, height)?
            } else if let Some(value) = content
                .get("canvasViewport")
                .filter(|value| !value.is_null())
            {
                let viewport: crate::output_canvas::CanvasViewport =
                    serde_json::from_value(value.clone())
                        .map_err(|error| format!("Canvas viewport is invalid: {error}"))?;
                let viewport = viewport
                    .validate()
                    .map_err(|error| format!("Canvas viewport is invalid: {error}"))?;
                if viewport.can_render_directly(width, height) {
                    self.try_render_layered_base_for(namespace, content, width, height)?
                } else {
                    let mut source_content = content.clone();
                    let source = source_content
                        .as_object_mut()
                        .ok_or_else(|| "Canvas output content must be an object.".to_string())?;
                    source.remove("canvasViewport");
                    source.remove("projectorCorrection");
                    cropped = Some(viewport);
                    self.try_render_layered_base_for(
                        namespace,
                        &source_content,
                        viewport.canvas_width,
                        viewport.canvas_height,
                    )?
                }
            } else {
                self.try_render_layered_base_for(namespace, content, width, height)?
            };
            return self.corrected_frame(namespace, source, cropped, correction, width, height);
        }
        self.corrected_frames.remove(namespace);

        if content
            .get("testPattern")
            .is_some_and(|value| !value.is_null())
        {
            return self.try_render_layered_base_for(namespace, content, width, height);
        }
        let Some(value) = content
            .get("canvasViewport")
            .filter(|value| !value.is_null())
        else {
            return self.try_render_layered_base_for(namespace, content, width, height);
        };
        let viewport: crate::output_canvas::CanvasViewport = serde_json::from_value(value.clone())
            .map_err(|error| format!("Canvas viewport is invalid: {error}"))?;
        let viewport = viewport
            .validate()
            .map_err(|error| format!("Canvas viewport is invalid: {error}"))?;
        if viewport.can_render_directly(width, height) {
            return self.try_render_layered_base_for(namespace, content, width, height);
        }
        let mut source_content = content.clone();
        source_content
            .as_object_mut()
            .ok_or_else(|| "Canvas output content must be an object.".to_string())?
            .remove("canvasViewport");
        let source = self.try_render_layered_base_for(
            namespace,
            &source_content,
            viewport.canvas_width,
            viewport.canvas_height,
        )?;
        crop_scale_layered_frame(&source, viewport, width, height)
    }

    /// Corrects a frame, or returns the last result while the picture under it is the same. A video
    /// has fewer pictures than its output has frames.
    fn corrected_frame(
        &mut self,
        namespace: &str,
        source: NativeLayeredFrame,
        viewport: Option<crate::output_canvas::CanvasViewport>,
        correction: crate::projector_correction::ProjectorCorrection,
        width: usize,
        height: usize,
    ) -> Result<NativeLayeredFrame, String> {
        if let Some(last) = self.corrected_frames.get(namespace).filter(|last| {
            (last.frame.width, last.frame.height) == (width, height)
                && last.viewport == viewport
                && last.correction == correction
                && last.source.shows_same_picture(&source)
        }) {
            let mut frame = last.frame.clone();
            frame.dynamic_media = source.dynamic_media;
            for layer in &mut frame.layers {
                layer.dynamic_media = source.dynamic_media;
            }
            return Ok(frame);
        }
        let frame = match viewport {
            Some(viewport) => apply_projector_correction(
                &crop_scale_layered_frame(&source, viewport, width, height)?,
                &correction,
            )?,
            None => apply_projector_correction(&source, &correction)?,
        };
        self.corrected_frames.insert(
            namespace.to_string(),
            CorrectedFrame {
                source,
                viewport,
                correction,
                frame: frame.clone(),
            },
        );
        Ok(frame)
    }

    pub fn try_render_key_fill_pair_for(
        &mut self,
        namespace: &str,
        content: &Value,
        width: usize,
        height: usize,
    ) -> Result<(NativeLayeredFrame, NativeLayeredFrame), String> {
        let signal: crate::key_fill::KeyFillSignal = serde_json::from_value(
            content
                .get("keyFillSignal")
                .cloned()
                .ok_or("Key/fill source signal is unavailable.")?,
        )
        .map_err(|error| format!("Invalid key/fill source signal: {error}"))?;
        if signal == crate::key_fill::KeyFillSignal::Key {
            return Err("A key signal cannot be rendered as a fill source.".into());
        }
        let mut source = content.clone();
        let source_fields = source
            .as_object_mut()
            .ok_or("Key/fill source must be an object.")?;
        for field in ["keyFillSignal", "keyFillSourceId", "keyFillPartnerId"] {
            source_fields.remove(field);
        }
        if content
            .get("projectorCorrection")
            .is_none_or(Value::is_null)
        {
            source_fields.insert("backgroundCss".into(), Value::String("transparent".into()));
        }
        let mut frame = self.try_render_layered_for(namespace, &source, width, height)?;
        frame.layers.retain(|layer| layer.id != "background-color");
        Ok((
            apply_key_fill_signal(frame.clone(), signal),
            apply_key_fill_signal(frame, crate::key_fill::KeyFillSignal::Key),
        ))
    }

    fn try_render_layered_base_for(
        &mut self,
        namespace: &str,
        content: &Value,
        width: usize,
        height: usize,
    ) -> Result<NativeLayeredFrame, String> {
        self.try_render_layered_base_for_at(namespace, content, width, height, Instant::now())
    }

    fn try_render_layered_base_for_at(
        &mut self,
        namespace: &str,
        content: &Value,
        width: usize,
        height: usize,
        frame_started: Instant,
    ) -> Result<NativeLayeredFrame, String> {
        if let Some(pattern) = content.get("testPattern").filter(|value| !value.is_null()) {
            self.object_build_transitions.reset_namespace(namespace);
            let seconds = crate::test_pattern::clock_seconds();
            let label = content
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let pixels = crate::test_pattern::render(
                pattern,
                width,
                height,
                seconds,
                label,
                &mut self.renderer,
            )?;
            let animated = crate::test_pattern::is_animated(pattern);
            let mut hasher = DefaultHasher::new();
            pattern.to_string().hash(&mut hasher);
            label.hash(&mut hasher);
            width.hash(&mut hasher);
            height.hash(&mut hasher);
            if animated {
                seconds.to_bits().hash(&mut hasher);
            }
            return Ok(NativeLayeredFrame {
                width,
                height,
                dynamic_media: animated,
                layers: vec![NativeLayerFrame {
                    id: format!("{namespace}:test-pattern"),
                    visual_key: hasher.finish(),
                    pixels: Arc::new(pixels),
                    bounds: Some(NativeLayerBounds {
                        x: 0,
                        y: 0,
                        width,
                        height,
                    }),
                    dynamic_media: animated,
                    replace: true,
                }],
            });
        }
        validate_object_links(content)?;
        validate_stage_previews(content)?;
        let timed = self.with_slide_fill_clocks(namespace, content);
        let content = timed.as_ref().unwrap_or(content);
        let object_build_entry = content
            .get("objectBuildEntryKey")
            .and_then(Value::as_str)
            .filter(|key| !key.trim().is_empty());
        let mut live_theme_slide = None;
        let build_visuals = match (object_build_entry, content.get("presentationThemeSlide")) {
            (Some(entry_key), Some(slide_value))
                if slide_value.get("ignoreBuilds").and_then(Value::as_bool) != Some(true) =>
            {
                let slide = parse_scene_slide_with_build_layers(slide_value, true)?;
                let build_step = slide
                    .source
                    .get("buildStep")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| {
                        "Live object builds require a numeric presentationThemeSlide.buildStep."
                            .to_string()
                    })?;
                let build_clock = content
                    .get("objectBuildStepStartedAtMsByStep")
                    .map(|value| {
                        native_object_builds::BuildStepClock::from_value(
                            value,
                            chrono::Utc::now().timestamp_millis() as f64,
                            build_step,
                        )
                    })
                    .transpose()?;
                let visuals = self.object_build_transitions.evaluate_slide_with_clock(
                    namespace,
                    entry_key,
                    build_step,
                    false,
                    slide.layers.iter().map(|layer| &layer.source),
                    frame_started,
                    build_clock.as_ref(),
                )?;
                live_theme_slide = Some(object_transform::fit_slide(slide, width, height));
                Some(visuals)
            }
            _ => {
                self.object_build_transitions.reset_namespace(namespace);
                None
            }
        };
        let build_animation_pending = build_visuals
            .as_ref()
            .is_some_and(|visuals| visuals.iter().any(|visual| visual.active || visual.pending));
        native_chart::prepare(content, &mut self.renderer)?;
        native_stage_previews::prepare(
            content,
            &mut self.stage_preview_renderers,
            &mut self.renderer,
        )?;
        let media_download_pending = prefetch_content(content);
        let now = native_output_elapsed_seconds();
        let scroll_elapsed_seconds = if content_has_scrolling_text(content, 0.0) {
            let key = content
                .get("scrollContentKey")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| scroll_content_key_for_value(content));
            native_scroll_elapsed_seconds(&key, now)
        } else {
            now
        };
        let playback = &content["backgroundPlaybackState"];
        let selection = json!([
            content["backgroundMediaPath"],
            content["backgroundSelectionId"],
            playback["clockRevision"]
        ]);
        let selection_state = self
            .media_selections
            .entry(namespace.to_string())
            .or_insert_with(|| {
                (
                    selection.clone(),
                    playback["currentTime"] == playback["inSeconds"],
                )
            });
        if selection_state.0 != selection {
            *selection_state = (selection, true);
        }
        self.renderer.prepare_video_start = selection_state.1;
        self.renderer.begin_frame();
        let mut layers = compose_layered_frame(
            namespace,
            content,
            FrameGeometry {
                width,
                height,
                scroll_elapsed_seconds,
            },
            media_download_pending,
            FrameResources {
                renderer: &mut self.renderer,
                background_image_cache: &mut self.background_image_cache,
                cache: &mut self.layer_cache,
            },
            SlideVisuals {
                build_visuals: build_visuals.as_deref(),
                live_theme_slide: live_theme_slide.as_ref(),
            },
        );
        selection_state.1 = self.renderer.prepare_video_start;
        // Cached layers can be as large as the canvas, so drop the ones this frame no longer shows.
        let announcement = format!("{namespace}:announcement");
        self.layer_cache.retain(|(cached, ..), layer| {
            cached != namespace && *cached != announcement || std::mem::take(&mut layer.used)
        });
        // Loading and composing the first incoming frame must not consume its transition.
        let transition_now = Instant::now();
        let transitioning = self.apply_layer_transitions(
            namespace,
            content,
            &mut layers,
            width,
            height,
            (frame_started, transition_now),
        );
        self.renderer.end_frame();
        let transitioning = transitioning?;
        let transitioning = self.apply_look_transition(
            namespace,
            content,
            &mut layers,
            width,
            height,
            transition_now,
        )? || transitioning;
        let dynamic_media = transitioning
            || build_animation_pending
            || media_download_pending
            || video_input_pending(content)
            || picture_delayed(content)
            || layers.iter().any(|layer| layer.dynamic_media);
        Ok(NativeLayeredFrame {
            width,
            height,
            layers,
            dynamic_media,
        })
    }
}

fn apply_key_fill_signal(
    frame: NativeLayeredFrame,
    signal: crate::key_fill::KeyFillSignal,
) -> NativeLayeredFrame {
    let mut flat = frame.flatten();
    crate::key_fill::convert_pixels(&mut flat.pixels, signal);
    let mut hasher = DefaultHasher::new();
    frame.width.hash(&mut hasher);
    frame.height.hash(&mut hasher);
    signal.hash(&mut hasher);
    for layer in &frame.layers {
        layer.visual_key.hash(&mut hasher);
    }
    NativeLayeredFrame {
        width: frame.width,
        height: frame.height,
        dynamic_media: frame.dynamic_media,
        layers: vec![NativeLayerFrame {
            id: "key-fill-signal".into(),
            visual_key: hasher.finish(),
            pixels: Arc::new(flat.pixels),
            bounds: Some(NativeLayerBounds {
                x: 0,
                y: 0,
                width: frame.width,
                height: frame.height,
            }),
            dynamic_media: frame.dynamic_media,
            replace: true,
        }],
    }
}

fn apply_projector_correction(
    frame: &NativeLayeredFrame,
    correction: &crate::projector_correction::ProjectorCorrection,
) -> Result<NativeLayeredFrame, String> {
    crate::output_canvas::CanvasSize {
        width: frame.width,
        height: frame.height,
    }
    .validate()?;
    let expected_len = frame
        .width
        .checked_mul(frame.height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "Projector correction frame is too large.".to_string())?;
    // A layer that replaces everything below it already is the whole picture.
    let source = match frame.layers.last() {
        Some(layer) if layer.replace => Cow::Borrowed(layer.pixels.as_slice()),
        _ => Cow::Owned(frame.flatten().pixels),
    };
    if source.len() != expected_len {
        return Err("Projector correction frame buffer has an invalid size.".into());
    }

    let pixels = correction.apply(source, frame.width, frame.height)?;

    let mut hasher = DefaultHasher::new();
    frame.width.hash(&mut hasher);
    frame.height.hash(&mut hasher);
    frame.dynamic_media.hash(&mut hasher);
    for layer in &frame.layers {
        layer.visual_key.hash(&mut hasher);
        layer.dynamic_media.hash(&mut hasher);
    }
    serde_json::to_string(correction)
        .map_err(|error| format!("Projector correction could not be serialized: {error}"))?
        .hash(&mut hasher);

    let dynamic_media = frame.dynamic_media;
    Ok(NativeLayeredFrame {
        width: frame.width,
        height: frame.height,
        dynamic_media,
        layers: vec![NativeLayerFrame {
            id: "projector-correction".to_string(),
            visual_key: hasher.finish(),
            pixels: Arc::new(pixels),
            bounds: Some(NativeLayerBounds {
                x: 0,
                y: 0,
                width: frame.width,
                height: frame.height,
            }),
            dynamic_media,
            replace: true,
        }],
    })
}

fn crop_scale_layered_frame(
    frame: &NativeLayeredFrame,
    viewport: crate::output_canvas::CanvasViewport,
    width: usize,
    height: usize,
) -> Result<NativeLayeredFrame, String> {
    let viewport = viewport.validate()?;
    crate::output_canvas::CanvasSize { width, height }.validate()?;
    if frame.width != viewport.canvas_width || frame.height != viewport.canvas_height {
        return Err("Canvas source frame dimensions do not match its viewport.".to_string());
    }
    if viewport.x == 0
        && viewport.y == 0
        && viewport.width == frame.width
        && viewport.height == frame.height
        && width == frame.width
        && height == frame.height
    {
        return Ok(frame.clone());
    }

    let destination_len = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "Canvas output frame is too large.".to_string())?;
    let (fitted_width, fitted_height) = if width * viewport.height <= height * viewport.width {
        (
            width,
            ((viewport.height as u128 * width as u128 + viewport.width as u128 / 2)
                / viewport.width as u128)
                .clamp(1, height as u128) as usize,
        )
    } else {
        (
            ((viewport.width as u128 * height as u128 + viewport.height as u128 / 2)
                / viewport.height as u128)
                .clamp(1, width as u128) as usize,
            height,
        )
    };
    let fitted_x = (width - fitted_width) / 2;
    let fitted_y = (height - fitted_height) / 2;
    let mut layers = Vec::with_capacity(frame.layers.len());
    for layer in &frame.layers {
        let cropped = layer.canvas_region(NativeLayerBounds {
            x: viewport.x,
            y: viewport.y,
            width: viewport.width,
            height: viewport.height,
        });
        let cropped =
            image::RgbaImage::from_raw(viewport.width as u32, viewport.height as u32, cropped)
                .ok_or_else(|| "Canvas crop pixel buffer is invalid.".to_string())?;
        let fitted_pixels = if viewport.width == fitted_width && viewport.height == fitted_height {
            cropped.into_raw()
        } else {
            let mut premultiplied = cropped.into_raw();
            for pixel in premultiplied.as_chunks_mut::<4>().0 {
                let alpha = u16::from(pixel[3]);
                for channel in &mut pixel[..3] {
                    *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
                }
            }
            let resized = image::RgbaImage::from_raw(
                viewport.width as u32,
                viewport.height as u32,
                premultiplied,
            )
            .ok_or_else(|| "Canvas crop pixel buffer is invalid.".to_string())?;
            let mut pixels = image::imageops::resize(
                &resized,
                fitted_width as u32,
                fitted_height as u32,
                image::imageops::FilterType::Triangle,
            )
            .into_raw();
            for pixel in pixels.as_chunks_mut::<4>().0 {
                let alpha = u16::from(pixel[3]);
                if let Some(alpha) = std::num::NonZeroU16::new(alpha) {
                    for channel in &mut pixel[..3] {
                        *channel =
                            ((u16::from(*channel) * 255 + alpha.get() / 2) / alpha).min(255) as u8;
                    }
                } else {
                    pixel[..3].fill(0);
                }
            }
            pixels
        };
        let mut pixels = vec![0; destination_len];
        let fitted_row_bytes = fitted_width * 4;
        for row in 0..fitted_height {
            let source_start = row * fitted_row_bytes;
            let destination_start = ((fitted_y + row) * width + fitted_x) * 4;
            pixels[destination_start..destination_start + fitted_row_bytes]
                .copy_from_slice(&fitted_pixels[source_start..source_start + fitted_row_bytes]);
        }
        if pixels.len() != destination_len {
            return Err("Canvas output pixel buffer has an invalid size.".to_string());
        }
        let (pixels, bounds) = trim_canvas(pixels, width, height, layer.replace);
        let mut hasher = DefaultHasher::new();
        layer.visual_key.hash(&mut hasher);
        viewport.canvas_width.hash(&mut hasher);
        viewport.canvas_height.hash(&mut hasher);
        viewport.x.hash(&mut hasher);
        viewport.y.hash(&mut hasher);
        viewport.width.hash(&mut hasher);
        viewport.height.hash(&mut hasher);
        width.hash(&mut hasher);
        height.hash(&mut hasher);
        layers.push(NativeLayerFrame {
            id: layer.id.clone(),
            visual_key: hasher.finish(),
            pixels,
            bounds,
            dynamic_media: layer.dynamic_media,
            replace: layer.replace,
        });
    }
    Ok(NativeLayeredFrame {
        width,
        height,
        layers,
        dynamic_media: frame.dynamic_media,
    })
}

impl NativeCompositor {
    /// The content with its slide fill videos bound to the shown slide occurrence.
    fn with_slide_fill_clocks(&mut self, namespace: &str, content: &Value) -> Option<Value> {
        let entry_key = content.get("slideEntryKey").unwrap_or(&Value::Null);
        let revision = self
            .fill_clocks
            .entry(namespace.to_string())
            .or_insert_with(|| native_fill_playback::FillClock::new(entry_key.clone()))
            .observe(entry_key);
        let mut timed = native_fill_playback::with_slide_fill_clocks(content, revision);
        if !self.renderer.static_images {
            native_fill_playback::bind_prop_videos(content, namespace, &mut timed);
        }
        timed
    }

    /// Replaces each changing layer (slide, media, props, messages) with a blend of what it
    /// showed before and what it shows now while its transition runs. Returns whether a
    /// transition frame was produced.
    fn apply_layer_transitions(
        &mut self,
        namespace: &str,
        content: &Value,
        layers: &mut Vec<NativeLayerFrame>,
        width: usize,
        height: usize,
        timing: (Instant, Instant),
    ) -> Result<bool, String> {
        let mut transitioning = false;
        let slide_context = TransitionLayer::Slide.context(content);
        let slide_key = slide_context
            .and_then(|context| context.get("key"))
            .or_else(|| content.get("slideEntryKey"))
            .filter(|key| !key.is_null());
        let previous_slide = self
            .layer_transitions
            .get_mut(&(namespace.into(), TransitionLayer::Slide));
        let media_context = TransitionLayer::Media.context(content);
        let slide_has_media = slide_context
            .and_then(|context| context.get("includesMedia"))
            .and_then(Value::as_bool)
            == Some(true);
        let removes_slide_media = previous_slide
            .as_ref()
            .is_some_and(|state| state.includes_media)
            && media_context
                .and_then(|context| context.get("key"))
                .is_none_or(Value::is_null);
        let previous_key = previous_slide
            .as_ref()
            .map(|state| &state.key)
            .filter(|key| !key.is_null());
        let slide_media_take =
            (slide_has_media || removes_slide_media) && previous_key != slide_key;
        // Keep the previous planes on air while the new sources start in parallel.
        // A disconnected camera must never hold a take indefinitely.
        let waiting_for_sources = previous_slide.is_some_and(|state| {
            let Some(key) =
                slide_key.filter(|key| **key != state.key && self.renderer.first_frame_pending())
            else {
                state.pending_take = None;
                return false;
            };
            if state
                .pending_take
                .as_ref()
                .is_none_or(|(pending, _)| pending != key)
            {
                state.pending_take = Some((key.clone(), timing.0));
            }
            state.pending_take.as_ref().is_some_and(|(_, start)| {
                timing.1.saturating_duration_since(*start) < std::time::Duration::from_millis(200)
            })
        });
        let media_pending =
            (slide_media_take || media_context.is_some()) && self.background_media_pending(content);
        let slide_waiting = waiting_for_sources
            || slide_media_take
                && media_pending
                && slide_context
                    .and_then(|context| context.get("transition"))
                    .filter(|value| !value.is_null())
                    .map(native_transitions::resolve)
                    .transpose()?
                    .flatten()
                    .is_some();
        // Compose independent media before the slide, which may need it as a backdrop.
        for layer in [
            TransitionLayer::Messages,
            TransitionLayer::Props,
            TransitionLayer::Media,
            TransitionLayer::Slide,
        ] {
            let waiting_for_media = match layer {
                TransitionLayer::Media if slide_waiting => continue,
                TransitionLayer::Media => media_pending,
                TransitionLayer::Slide => slide_waiting,
                _ => waiting_for_sources,
            };
            transitioning |= self.apply_layer_transition(
                layer,
                namespace,
                content,
                layers,
                (width, height),
                timing,
                waiting_for_media,
                slide_media_take,
            )?;
        }
        Ok(transitioning)
    }

    fn background_media_pending(&self, content: &Value) -> bool {
        if !self.renderer.static_images && content.get("backgroundMotionDesign").is_some() {
            return !crate::motion_background::live_shader_ready();
        }
        picture_delayed(content)
            || content["backgroundMediaType"].as_str().is_some_and(|kind| {
                matches!(kind, "image" | "video")
                    && content
                        .get("backgroundMediaPath")
                        .or_else(|| content.get("backgroundMediaUrl"))
                        .and_then(local_media_path)
                        .is_none_or(|path| {
                            kind == "video"
                                && (content["backgroundPlaybackState"]["delayed"] == true
                                    || !self.renderer.video_frame_ready(&path))
                        })
            })
    }

    /// When an Audience Look was applied (its token changed), replaces the whole frame with a dissolve
    /// from the previous frame to the new one over the look's duration. That fades layers the look turns
    /// off or on and crossfades a changed theme or mask. A duration of 0 cuts.
    fn apply_look_transition(
        &mut self,
        namespace: &str,
        content: &Value,
        layers: &mut Vec<NativeLayerFrame>,
        width: usize,
        height: usize,
        now: Instant,
    ) -> Result<bool, String> {
        let Some(look) = content.get("lookTransition").and_then(Value::as_object) else {
            self.look_transitions.remove(namespace);
            return Ok(false);
        };
        let token = look.get("token").cloned().unwrap_or(Value::Null);
        let seconds = look
            .get("seconds")
            .and_then(Value::as_f64)
            .ok_or("An Audience Look transition requires seconds.")?;
        let plane = |layers: &[NativeLayerFrame]| {
            NativeLayeredFrame {
                width,
                height,
                layers: layers.to_vec(),
                dynamic_media: false,
            }
            .flatten()
            .pixels
        };
        let first_frame = !self.look_transitions.contains_key(namespace);
        let state = self
            .look_transitions
            .entry(namespace.to_string())
            .or_default();
        if !first_frame && state.token != token {
            let spec = native_transitions::resolve(
                &json!({ "effectId": native_transitions::DISSOLVE_ID, "durationSeconds": seconds }),
            )?;
            state.active = spec.map(|spec| {
                let from = state
                    .active
                    .as_ref()
                    .and(state.displayed.take())
                    .filter(|pixels| pixels.len() == width * height * 4)
                    .map(Arc::unwrap_or_clone)
                    .unwrap_or_else(|| plane(&state.layers));
                native_transitions::ActiveTransition {
                    spec,
                    started: now,
                    from,
                }
            });
        }
        state.token = token;
        state.layers.clone_from(layers);
        let Some(active) = state.active.as_ref() else {
            return Ok(false);
        };
        let progress = active.progress(now);
        if progress >= 1.0 || active.from.len() != width * height * 4 {
            state.active = None;
            state.displayed = None;
            return Ok(false);
        }
        let to = plane(layers);
        let mut blended = vec![0; to.len()];
        native_transitions::blend_object(
            &active.spec,
            progress,
            &active.from,
            &to,
            &mut blended,
            width,
            height,
        );
        let blended = Arc::new(blended);
        state.displayed = Some(Arc::clone(&blended));
        let mut hasher = DefaultHasher::new();
        progress.to_bits().hash(&mut hasher);
        *layers = vec![NativeLayerFrame {
            id: "look-transition".into(),
            visual_key: hasher.finish(),
            pixels: blended,
            bounds: Some(NativeLayerBounds {
                x: 0,
                y: 0,
                width,
                height,
            }),
            dynamic_media: true,
            replace: true,
        }];
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_layer_transition(
        &mut self,
        layer: TransitionLayer,
        namespace: &str,
        content: &Value,
        layers: &mut Vec<NativeLayerFrame>,
        (width, height): (usize, usize),
        (frame_started, now): (Instant, Instant),
        waiting_for_media: bool,
        slide_media_take: bool,
    ) -> Result<bool, String> {
        let state_key = (namespace.to_string(), layer);
        let context = layer.context(content);
        let slide = layer == TransitionLayer::Slide;
        if context.is_none() && !slide {
            self.layer_transitions.remove(&state_key);
            return Ok(false);
        }
        let key = context
            .and_then(|context| context.get("key"))
            .or_else(|| slide.then(|| content.get("slideEntryKey")).flatten())
            .cloned()
            .unwrap_or(Value::Null);
        let spec = match context
            .and_then(|context| context.get("transition"))
            .filter(|value| !value.is_null())
        {
            Some(value) => native_transitions::resolve(value)?,
            None => None,
        };
        let in_plane = |frame: &NativeLayerFrame, backdrop| {
            layer.contains(&frame.id) || (backdrop && layer_rank(&frame.id) <= 5)
        };
        let group = layers
            .iter()
            .filter(|frame| in_plane(frame, slide))
            .cloned()
            .collect::<Vec<_>>();
        // A slide with a replacement plane needs its backdrop on both sides of the blend.
        let has_slide_backdrop = |group: &[NativeLayerFrame]| {
            group
                .iter()
                .any(|frame| frame.replace && is_slide_layer(&frame.id))
        };
        let blendable = slide || !group.iter().any(|frame| frame.replace);
        let canvas = NativeLayerBounds {
            x: 0,
            y: 0,
            width,
            height,
        };
        let plane = |layers: Vec<NativeLayerFrame>| {
            if let [layer] = layers.as_slice() {
                return layer.canvas_region(canvas);
            }
            NativeLayeredFrame {
                width,
                height,
                layers,
                dynamic_media: false,
            }
            .flatten()
            .pixels
        };
        let indices = |layers: &[NativeLayerFrame], replace: bool| {
            layers
                .iter()
                .enumerate()
                .filter_map(|(index, frame)| in_plane(frame, replace).then_some(index))
                .collect::<Vec<_>>()
        };
        let transition_frame = |pixels, replace, visual_key| NativeLayerFrame {
            id: layer.plane_id().into(),
            visual_key,
            pixels,
            bounds: Some(canvas),
            dynamic_media: true,
            replace,
        };
        let mut first_frame = !self.layer_transitions.contains_key(&state_key);
        let state = self.layer_transitions.entry(state_key).or_default();
        if state.size != (width, height) {
            if !state.layers.is_empty() || state.displayed.is_some() {
                *state = LayerTransitionState::default();
                first_frame = true;
            }
            state.size = (width, height);
        }
        let outgoing = |state: &LayerTransitionState, replace: bool| {
            if let Some(pixels) = state.displayed.as_ref().filter(|_| state.active.is_some()) {
                if replace && !state.replace {
                    let mut backdrop = state
                        .layers
                        .iter()
                        .filter(|frame| !is_slide_layer(&frame.id))
                        .cloned()
                        .collect::<Vec<_>>();
                    backdrop.push(transition_frame(Arc::clone(pixels), false, 0));
                    return plane(backdrop);
                }
                return pixels.as_ref().clone();
            }
            plane(
                state
                    .layers
                    .iter()
                    .filter(|frame| in_plane(frame, replace))
                    .cloned()
                    .collect(),
            )
        };
        let mut refresh_video =
            |layers: &mut [NativeLayerFrame], (video, sampled_at): &(Value, Instant)| {
                let Some(previous) = layers
                    .iter_mut()
                    .find(|frame| TransitionLayer::Media.contains(&frame.id))
                else {
                    return false;
                };
                let elapsed = now.saturating_duration_since(*sampled_at).as_secs_f64();
                let frame = render_native_layer(
                    namespace,
                    previous.id.clone(),
                    json!([previous.visual_key, elapsed]),
                    true,
                    FrameGeometry {
                        width,
                        height,
                        scroll_elapsed_seconds: native_output_elapsed_seconds(),
                    },
                    &mut self.layer_cache,
                    |target| {
                        paint_background_media(
                            target,
                            video,
                            &mut self.renderer,
                            &mut self.background_image_cache,
                            Some(elapsed),
                            None,
                        )
                    },
                );
                if frame.bounds.is_none() {
                    return false;
                }
                *previous = frame;
                true
            };
        if waiting_for_media {
            // Keep showing and advancing the existing scene, including any running fade.
            if let Some(video) = &state.video {
                refresh_video(&mut state.layers, video);
            }
            let indices = indices(layers, slide);
            let insert_at = indices.first().copied().unwrap_or_else(|| {
                layers
                    .iter()
                    .position(|frame| layer_rank(&frame.id) > state.rank)
                    .unwrap_or(layers.len())
            });
            for index in indices.iter().rev() {
                layers.remove(*index);
            }
            layers.splice(insert_at..insert_at, state.layers.iter().cloned());
        } else {
            if let Some(rank) = group.iter().map(|frame| layer_rank(&frame.id)).max() {
                state.rank = rank;
            }
            if !first_frame && state.key != key {
                state.fading_video = None;
                let change = match layer {
                    TransitionLayer::Media if slide_media_take => None,
                    TransitionLayer::Props => {
                        match context.and_then(|context| {
                            props_change_transition(&state.key, &state.transitions, context)
                        }) {
                            Some(value) => native_transitions::resolve(value)?,
                            None => None,
                        }
                    }
                    // A cleared layer without its own transition leaves with the outgoing one's.
                    _ if key.is_null() => spec.clone().or_else(|| state.spec.clone()),
                    _ => spec.clone(),
                };
                state.active = match change.filter(|_| blendable) {
                    Some(spec) => {
                        let replace = slide
                            && (slide_media_take
                                || has_slide_backdrop(&group)
                                || has_slide_backdrop(&state.layers)
                                || (state.active.is_some() && state.replace));
                        let from = outgoing(state, replace);
                        if (state.active.is_none() || state.replace == replace)
                            && (layer == TransitionLayer::Media || replace)
                        {
                            if let Some(source) = state.video.take() {
                                let outgoing_layers = state
                                    .layers
                                    .iter()
                                    .filter(|frame| in_plane(frame, replace))
                                    .cloned()
                                    .collect();
                                let interrupted = state.active.take().map(|previous| {
                                    let progress = previous.progress(now);
                                    (previous, progress)
                                });
                                state.fading_video = Some(FadingVideo {
                                    source,
                                    layers: outgoing_layers,
                                    interrupted,
                                });
                            }
                        }
                        state.replace = replace;
                        Some(native_transitions::ActiveTransition {
                            spec,
                            started: now,
                            from,
                        })
                    }
                    None => None,
                };
            }
            state.key = key;
            state.spec = spec;
            state.includes_media = context
                .and_then(|context| context.get("includesMedia"))
                .and_then(Value::as_bool)
                == Some(true);
            state.transitions = context
                .and_then(|context| context.get("transitions"))
                .cloned()
                .unwrap_or(Value::Null);
            if layer == TransitionLayer::Media || slide {
                state.video = (content["backgroundMediaType"] == "video"
                    && content["backgroundPlaybackState"]["status"] == "playing"
                    && content["backgroundPlaybackState"]["rate"]
                        .as_f64()
                        .is_some_and(|rate| rate > 0.0))
                .then(|| {
                    (
                        selected_content(content, BACKGROUND_VIDEO_FIELDS),
                        frame_started,
                    )
                });
            }
            state.layers = group;
        }
        let Some(active) = state.active.as_mut() else {
            state.displayed = None;
            return Ok(waiting_for_media);
        };
        let progress = active.progress(now);
        if progress >= 1.0
            || active.from.len() != width * height * 4
            || (!waiting_for_media && !blendable)
        {
            state.active = None;
            state.fading_video = None;
            state.displayed = None;
            return Ok(waiting_for_media);
        }
        if let Some(fading) = &mut state.fading_video {
            if refresh_video(&mut fading.layers, &fading.source) {
                let picture = plane(fading.layers.clone());
                if let Some((previous, progress)) = &fading.interrupted {
                    native_transitions::blend(
                        &previous.spec,
                        *progress,
                        &previous.from,
                        &picture,
                        &mut active.from,
                        width,
                        height,
                    );
                } else {
                    active.from = picture;
                }
            }
        }
        let indices = indices(layers, state.replace);
        let blended = if progress == 0.0
            && matches!(
                active.spec.kind,
                native_transitions::TransitionKind::Dissolve
                    | native_transitions::TransitionKind::Fade
            ) {
            active.from.clone()
        } else {
            let to = plane(indices.iter().map(|index| layers[*index].clone()).collect());
            let mut blended = vec![0; to.len()];
            native_transitions::blend(
                &active.spec,
                progress,
                &active.from,
                &to,
                &mut blended,
                width,
                height,
            );
            blended
        };
        let blended = Arc::new(blended);
        state.displayed = Some(Arc::clone(&blended));
        let anchor_rank = match layer {
            TransitionLayer::Slide => 1,
            _ => state.rank,
        };
        let insert_at = indices
            .last()
            .map(|index| index + 1 - indices.len())
            .unwrap_or_else(|| {
                layers
                    .iter()
                    .position(|frame| layer_rank(&frame.id) > anchor_rank)
                    .unwrap_or(layers.len())
            });
        for index in indices.iter().rev() {
            layers.remove(*index);
        }
        let mut hasher = DefaultHasher::new();
        progress.to_bits().hash(&mut hasher);
        layers.insert(
            insert_at.min(layers.len()),
            transition_frame(blended, state.replace, hasher.finish()),
        );
        Ok(true)
    }
}

/// The layers whose changes play library transitions on native output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TransitionLayer {
    Slide,
    Media,
    Props,
    Messages,
}

impl TransitionLayer {
    fn context(self, content: &Value) -> Option<&Map<String, Value>> {
        let layers = content.get("layerTransitions");
        let context = match self {
            Self::Slide => content.get("slideTransition"),
            Self::Media => layers.and_then(|value| value.get("media")),
            Self::Props => layers.and_then(|value| value.get("props")),
            Self::Messages => layers.and_then(|value| value.get("messages")),
        };
        context.and_then(Value::as_object)
    }

    fn contains(self, id: &str) -> bool {
        match self {
            Self::Slide => is_slide_layer(id),
            Self::Media => matches!(id, "background-media" | "foreground-media"),
            Self::Props => id.starts_with("prop-"),
            Self::Messages => id == "message" || id.starts_with("message-"),
        }
    }

    fn plane_id(self) -> &'static str {
        match self {
            Self::Slide => "slide-transition",
            Self::Media => "media-transition",
            Self::Props => "props-transition",
            Self::Messages => "messages-transition",
        }
    }
}

/// The transition of a prop change: the first prop that appears plays its own; otherwise
/// the first prop that leaves plays the one it had while it was shown.
fn props_change_transition<'a>(
    previous_key: &Value,
    previous_transitions: &'a Value,
    context: &'a Map<String, Value>,
) -> Option<&'a Value> {
    let ids = |value: Option<&Value>| {
        value
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let before = ids(Some(previous_key));
    let after = ids(context.get("key"));
    let lookup = |transitions: Option<&'a Value>, id: &str| {
        transitions
            .and_then(|transitions| transitions.get(id))
            .filter(|value| !value.is_null())
    };
    match after.iter().find(|id| !before.contains(id)) {
        Some(entering) => lookup(context.get("transitions"), entering),
        None => before
            .iter()
            .find(|id| !after.contains(id))
            .and_then(|leaving| lookup(Some(previous_transitions), leaving)),
    }
}

/// Stacking order of the native layers, for placing a cleared layer's outgoing plane.
fn layer_rank(id: &str) -> u8 {
    match id {
        "background-color" => 0,
        "background-media" => 2,
        "theme-background" => 3,
        "foreground-media" | "media-transition" => 4,
        "slide-transition" | "fallback-text" => 5,
        "props-transition" => 6,
        "messages-transition" | "message" => 9,
        _ if id.starts_with("video-input-") => 1,
        _ if id.starts_with("theme-layer-") => 5,
        _ if id.starts_with("ccli-layer-") => 5,
        _ if id.starts_with("announcement-") => 6,
        _ if id.starts_with("prop-") => 6,
        _ if id.starts_with("stage-") => 7,
        _ if id.starts_with("mask") => 8,
        _ if id.starts_with("message-") => 9,
        _ => 10,
    }
}

fn is_slide_layer(id: &str) -> bool {
    id == "theme-background"
        || id == "fallback-text"
        || id.starts_with("theme-layer-")
        || id.starts_with("ccli-layer-")
}

impl Default for NativeCompositor {
    fn default() -> Self {
        Self::new()
    }
}

struct FrameGeometry {
    width: usize,
    height: usize,
    scroll_elapsed_seconds: f64,
}

struct SlideVisuals<'a> {
    build_visuals: Option<&'a [native_object_builds::BuildVisual]>,
    live_theme_slide: Option<&'a SceneSlide>,
}

struct FrameResources<'a> {
    renderer: &'a mut NativeRenderRuntime,
    background_image_cache: &'a mut VecDeque<CachedBackgroundImage>,
    cache: &'a mut NativeLayerCache,
}

#[derive(Clone, Copy)]
struct ImageEffects<'a> {
    effects: &'a [crate::native_media_effects::ResolvedEffect],
    colors: ColorAdjustment,
}

impl ImageEffects<'_> {
    fn animate(&self) -> bool {
        self.effects.iter().any(|effect| effect.animates())
    }
}

struct ImagePlacement<'a> {
    scale: &'a str,
    transform: Option<&'a serde_json::Map<String, Value>>,
    /// The size of the source when the picture may be decoded smaller. A crop counts in its pixels.
    picture_size: Option<(u32, u32)>,
    filter: image::imageops::FilterType,
}

struct PixelSurface<'a> {
    pixels: &'a mut [u8],
    width: usize,
    height: usize,
}

struct ImageStyle<'a> {
    scale: &'a str,
    alignment: &'a str,
    opacity: f32,
    layer: &'a serde_json::Map<String, Value>,
    shape: Option<&'a ShapeGeometry>,
    crop_scale_x: f64,
    crop_scale_y: f64,
    /// With a size, the crop counts in pixels of that picture from its own edges. Without one it counts in
    /// slide units from the edges of the object.
    picture_size: Option<(u32, u32)>,
    feather_amount: ShapeFeather,
    filter: image::imageops::FilterType,
}

struct ImageRect {
    left: isize,
    top: isize,
    target_width: usize,
    target_height: usize,
}

struct ShapeFill<'a> {
    css: &'a str,
    opacity: f32,
    geometry: &'a ShapeGeometry,
    feather_amount: ShapeFeather,
}

struct ShapeBounds {
    left: isize,
    top: isize,
    right: isize,
    bottom: isize,
}

struct RectStroke<'a> {
    stroke_width: isize,
    css: &'a str,
    opacity: f32,
    stroke_style: Option<&'a str>,
    scale: f32,
}

struct ShapeStroke<'a> {
    stroke_width: isize,
    color: &'a str,
    opacity: f32,
    geometry: &'a ShapeGeometry,
    stroke_style: Option<&'a str>,
    scale: f32,
    feather_amount: ShapeFeather,
}

struct TextLayerOptions<'a> {
    fallback: &'a str,
    linked_text_context: &'a Value,
    use_presentation_text: bool,
    paint_box: bool,
}

struct RenderTarget<'a> {
    pixels: &'a mut [u8],
    width: usize,
    height: usize,
    dynamic_media: bool,
    scroll_elapsed_seconds: f64,
}

/// The renderer's CSS/SVG shape vocabulary expressed as normalized geometry.
///
/// Keeping this as a small raster mask rather than a second scene schema lets
/// fills, media fills, and borders all use the same clipping rules. The
/// normalized coordinates are local to a layer's bounds, including custom paths.
#[derive(Debug, Clone)]
enum ShapeGeometry {
    Rectangle,
    RoundedRectangle {
        radius_x: f32,
        radius_y: f32,
    },
    Ellipse,
    Polygon(Vec<(f32, f32)>),
    Path {
        points: Vec<(f32, f32)>,
        closed: bool,
    },
}

#[derive(Clone, Copy)]
struct PathAnchor {
    position: (f32, f32),
    incoming: Option<(f32, f32)>,
    outgoing: Option<(f32, f32)>,
    curved: bool,
}

fn layer_point(value: &Value) -> Option<(f64, f64)> {
    Some((json_number(value.get("x"))?, json_number(value.get("y"))?))
}

fn finite_f32(value: f64) -> Option<f32> {
    let value = value as f32;
    value.is_finite().then_some(value)
}

fn append_path_segment(points: &mut Vec<(f32, f32)>, start: PathAnchor, end: PathAnchor) {
    if start.curved || end.curved {
        let (Some(control1), Some(control2)) = (start.outgoing, end.incoming) else {
            return;
        };
        flatten_cubic(start.position, control1, control2, end.position, 0, points);
    } else {
        points.push(end.position);
    }
}

fn path_curve_handles_complete(anchors: &[PathAnchor], closed: bool) -> bool {
    let complete = |start: &PathAnchor, end: &PathAnchor| {
        !(start.curved || end.curved) || (start.outgoing.is_some() && end.incoming.is_some())
    };
    anchors.windows(2).all(|pair| complete(&pair[0], &pair[1]))
        && (!closed || complete(anchors.last().unwrap(), &anchors[0]))
}

fn flatten_cubic(
    start: (f32, f32),
    control1: (f32, f32),
    control2: (f32, f32),
    end: (f32, f32),
    depth: u8,
    points: &mut Vec<(f32, f32)>,
) {
    if depth >= 12 || cubic_flatness(start, control1, control2, end) <= 0.5 {
        points.push(end);
        return;
    }
    let midpoint =
        |left: (f32, f32), right: (f32, f32)| ((left.0 + right.0) * 0.5, (left.1 + right.1) * 0.5);
    let a = midpoint(start, control1);
    let b = midpoint(control1, control2);
    let c = midpoint(control2, end);
    let d = midpoint(a, b);
    let e = midpoint(b, c);
    let split = midpoint(d, e);
    flatten_cubic(start, a, d, split, depth + 1, points);
    flatten_cubic(split, e, c, end, depth + 1, points);
}

fn cubic_flatness(
    start: (f32, f32),
    control1: (f32, f32),
    control2: (f32, f32),
    end: (f32, f32),
) -> f32 {
    point_segment_distance(control1.0, control1.1, start.0, start.1, end.0, end.1).max(
        point_segment_distance(control2.0, control2.1, start.0, start.1, end.0, end.1),
    )
}

impl ShapeGeometry {
    fn from_layer(
        layer: &serde_json::Map<String, Value>,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Self {
        if let Some(points) = layer.get("pathPoints").and_then(Value::as_array) {
            let local_coordinates = match layer.get("pathCoordinateSpace").and_then(Value::as_str) {
                Some("local") => true,
                Some("slide") | None => false,
                Some(_) => {
                    return Self::Path {
                        points: Vec::new(),
                        closed: false,
                    }
                }
            };
            let anchors = points
                .iter()
                .filter_map(|point| {
                    let point = point.as_object()?;
                    let point_x = json_number(point.get("x"))?;
                    let point_y = json_number(point.get("y"))?;
                    let point_x = if local_coordinates {
                        point_x
                    } else {
                        point_x - x
                    };
                    let point_y = if local_coordinates {
                        point_y
                    } else {
                        point_y - y
                    };
                    let coordinates = |key: &str| -> Option<(f32, f32)> {
                        let point = layer_point(point.get(key)?)?;
                        let x = if local_coordinates {
                            point.0
                        } else {
                            point.0 - x
                        };
                        let y = if local_coordinates {
                            point.1
                        } else {
                            point.1 - y
                        };
                        Some((finite_f32(x)?, finite_f32(y)?))
                    };
                    let curved = point
                        .get("curved")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let incoming = coordinates("q0");
                    let outgoing = coordinates("q1");
                    if curved && (incoming.is_none() || outgoing.is_none()) {
                        return None;
                    }
                    Some(PathAnchor {
                        position: (finite_f32(point_x)?, finite_f32(point_y)?),
                        incoming,
                        outgoing,
                        curved,
                    })
                })
                .collect::<Vec<_>>();
            if anchors.len() != points.len() || anchors.len() < 2 {
                return Self::Path {
                    points: Vec::new(),
                    closed: false,
                };
            }
            let closed = layer
                .get("closedPath")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !path_curve_handles_complete(&anchors, closed) {
                return Self::Path {
                    points: Vec::new(),
                    closed: false,
                };
            }
            let mut points = vec![anchors[0].position];
            for pair in anchors.windows(2) {
                append_path_segment(&mut points, pair[0], pair[1]);
            }
            if closed {
                append_path_segment(&mut points, *anchors.last().unwrap(), anchors[0]);
            }
            let (Some(width), Some(height)) = (finite_f32(width), finite_f32(height)) else {
                return Self::Path {
                    points: Vec::new(),
                    closed: false,
                };
            };
            if width <= 0.0 || height <= 0.0 {
                return Self::Path {
                    points: Vec::new(),
                    closed: false,
                };
            }
            let points = points
                .into_iter()
                .map(|(x, y)| (x / width, y / height))
                .collect::<Vec<_>>();
            if points.len() > 1 {
                return Self::Path { points, closed };
            }
        }

        let shape = layer
            .get("shape")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match shape.as_str() {
            "rounded-rect" => {
                let roundness = rounded_rectangle_roundness(layer.get("shapeSettings"));
                let radius = (width.min(height) * roundness * 0.5).max(0.0);
                Self::RoundedRectangle {
                    radius_x: (radius / width.max(1.0)).min(0.5) as f32,
                    radius_y: (radius / height.max(1.0)).min(0.5) as f32,
                }
            }
            "ellipse" => Self::Ellipse,
            "triangle" => Self::Polygon(normalized_polygon(&[
                (50.0, 0.0),
                (100.0, 100.0),
                (0.0, 100.0),
            ])),
            "right-triangle" => Self::Polygon(normalized_polygon(&[
                (0.0, 0.0),
                (100.0, 100.0),
                (0.0, 100.0),
            ])),
            "rhombus" => Self::Polygon(normalized_polygon(&[
                (50.0, 0.0),
                (100.0, 50.0),
                (50.0, 100.0),
                (0.0, 50.0),
            ])),
            "polygon" => {
                let side_setting = layer
                    .get("shapeSettings")
                    .and_then(Value::as_object)
                    .and_then(|settings| settings.get("sides"));
                if let Some(sides) = side_setting {
                    Self::Polygon(sides.as_u64().and_then(regular_polygon).unwrap_or_default())
                } else if layer
                    .get("shapeSettings")
                    .is_some_and(|settings| !settings.is_object())
                {
                    Self::Polygon(Vec::new())
                } else {
                    Self::Polygon(normalized_polygon(&[
                        (25.0, 5.0),
                        (75.0, 5.0),
                        (100.0, 50.0),
                        (75.0, 95.0),
                        (25.0, 95.0),
                        (0.0, 50.0),
                    ]))
                }
            }
            "star" => {
                let settings = layer.get("shapeSettings").and_then(Value::as_object);
                if let Some(settings) = settings.filter(|settings| {
                    settings.contains_key("points") || settings.contains_key("innerRadius")
                }) {
                    // The inner radius is a fraction of the outer one; imported ProPresenter stars carry both.
                    let points = settings.get("points").and_then(Value::as_u64).unwrap_or(5);
                    let inner = settings
                        .get("innerRadius")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.4);
                    Self::Polygon(regular_star(points, inner).unwrap_or_default())
                } else {
                    Self::Polygon(normalized_polygon(&[
                        (50.0, 0.0),
                        (61.0, 35.0),
                        (98.0, 35.0),
                        (68.0, 56.0),
                        (79.0, 91.0),
                        (50.0, 70.0),
                        (21.0, 91.0),
                        (32.0, 56.0),
                        (2.0, 35.0),
                        (39.0, 35.0),
                    ]))
                }
            }
            "arrow" => {
                let settings = layer.get("shapeSettings");
                let corner = settings
                    .and_then(Value::as_object)
                    .and_then(|settings| settings.get("arrowCorner"));
                if let Some(corner) = corner {
                    Self::Polygon(normalized_arrow(corner).unwrap_or_default())
                } else if settings.is_some_and(|settings| !settings.is_object()) {
                    Self::Polygon(Vec::new())
                } else {
                    Self::Polygon(normalized_polygon(&[
                        (0.0, 35.0),
                        (62.0, 35.0),
                        (62.0, 15.0),
                        (100.0, 50.0),
                        (62.0, 85.0),
                        (62.0, 65.0),
                        (0.0, 65.0),
                    ]))
                }
            }
            "double-arrow" => {
                if let Some(corner) = layer
                    .get("shapeSettings")
                    .and_then(|s| s.get("arrowCorner"))
                {
                    let points = double_arrow_points(corner)
                        .map(|points| points.map(|(x, y)| (x as f32, y as f32)).to_vec());
                    Self::Polygon(points.unwrap_or_default())
                } else {
                    Self::Polygon(normalized_polygon(&[
                        (0.0, 50.0),
                        (28.0, 15.0),
                        (28.0, 35.0),
                        (72.0, 35.0),
                        (72.0, 15.0),
                        (100.0, 50.0),
                        (72.0, 85.0),
                        (72.0, 65.0),
                        (28.0, 65.0),
                        (28.0, 85.0),
                    ]))
                }
            }
            _ => Self::Rectangle,
        }
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        if !(x.is_finite() && y.is_finite()) {
            return false;
        }
        match self {
            Self::Rectangle => (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
            Self::RoundedRectangle { radius_x, radius_y } => {
                if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                    return false;
                }
                let radius_x = (*radius_x).min(0.5);
                let radius_y = (*radius_y).min(0.5);
                if radius_x <= 0.0 || radius_y <= 0.0 {
                    return true;
                }
                let corner_x = if x < radius_x {
                    radius_x
                } else if x > 1.0 - radius_x {
                    1.0 - radius_x
                } else {
                    return true;
                };
                let corner_y = if y < radius_y {
                    radius_y
                } else if y > 1.0 - radius_y {
                    1.0 - radius_y
                } else {
                    return true;
                };
                let dx = (x - corner_x) / radius_x;
                let dy = (y - corner_y) / radius_y;
                dx * dx + dy * dy <= 1.0
            }
            Self::Ellipse => {
                if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                    return false;
                }
                let dx = x - 0.5;
                let dy = y - 0.5;
                dx * dx + dy * dy <= 0.25
            }
            Self::Polygon(points) => point_in_polygon(points, x, y),
            Self::Path { points, closed } => *closed && point_in_polygon(points, x, y),
        }
    }

    fn is_rectangle(&self) -> bool {
        matches!(self, Self::Rectangle)
    }

    fn is_closed(&self) -> bool {
        !matches!(self, Self::Path { closed: false, .. })
    }
}

fn normalized_polygon(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    points
        .iter()
        .map(|(x, y)| (*x / 100.0, *y / 100.0))
        .collect()
}

fn normalized_arrow(corner: &Value) -> Option<Vec<(f32, f32)>> {
    let (x, y) = layer_point(corner)?;
    let (x, y) = (finite_f32(x)?, finite_f32(y)?);
    Some(vec![
        (0.0, y),
        (x, y),
        (x, 0.0),
        (1.0, 0.5),
        (x, 1.0),
        (x, 1.0 - y),
        (0.0, 1.0 - y),
    ])
}

pub(crate) fn double_arrow_points(corner: &Value) -> Option<[(f64, f64); 10]> {
    let (x, y) = layer_point(corner)?;
    if !(0.5..=1.0).contains(&x) || !(0.0..=0.5).contains(&y) {
        return None;
    }
    Some([
        (0.0, 0.5),
        (1.0 - x, 0.0),
        (1.0 - x, y),
        (x, y),
        (x, 0.0),
        (1.0, 0.5),
        (x, 1.0),
        (x, 1.0 - y),
        (1.0 - x, 1.0 - y),
        (1.0 - x, 1.0),
    ])
}

pub fn rounded_rectangle_roundness(settings: Option<&Value>) -> f64 {
    settings
        .and_then(Value::as_object)
        .and_then(|settings| settings.get("roundness"))
        .map(|value| json_number(Some(value)).unwrap_or(0.0))
        .unwrap_or_else(|| {
            if settings.is_some_and(|settings| !settings.is_object()) {
                0.0
            } else {
                0.14
            }
        })
}

pub const STAR_POINTS: std::ops::RangeInclusive<u64> = 3..=256;

fn regular_star(points: u64, inner: f64) -> Option<Vec<(f32, f32)>> {
    if !STAR_POINTS.contains(&points) || !(0.0..=1.0).contains(&inner) {
        return None;
    }
    let start = -std::f32::consts::FRAC_PI_2;
    let step = std::f32::consts::PI / points as f32;
    Some(
        (0..points * 2)
            .map(|index| {
                let angle = start + index as f32 * step;
                let radius = if index % 2 == 0 {
                    0.5
                } else {
                    0.5 * inner as f32
                };
                (0.5 + radius * angle.cos(), 0.5 + radius * angle.sin())
            })
            .collect(),
    )
}

fn regular_polygon(sides: u64) -> Option<Vec<(f32, f32)>> {
    if !(3..=256).contains(&sides) {
        return None;
    }
    let start = -std::f32::consts::FRAC_PI_2;
    Some(
        (0..sides)
            .map(|index| {
                let angle = start + index as f32 * std::f32::consts::TAU / sides as f32;
                (0.5 + 0.5 * angle.cos(), 0.5 + 0.5 * angle.sin())
            })
            .collect(),
    )
}

fn point_in_polygon(points: &[(f32, f32)], x: f32, y: f32) -> bool {
    if points.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut previous = points[points.len() - 1];
    for current in points {
        let crosses = (current.1 > y) != (previous.1 > y);
        if crosses {
            let intersection =
                (previous.0 - current.0) * (y - current.1) / (previous.1 - current.1) + current.0;
            if x < intersection {
                inside = !inside;
            }
        }
        previous = *current;
    }
    inside
}

fn json_number(value: Option<&Value>) -> Option<f64> {
    let parsed = match value? {
        Value::Number(value) => value.as_f64(),
        Value::String(value) => value.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    parsed.is_finite().then_some(parsed)
}

/// Whether this `mediaRotation` swaps the sides of the picture.
pub fn quarter_turned(rotation: Option<&Value>) -> bool {
    json_number(rotation).is_some_and(|value| matches!(normalize_degrees(value), 90.0 | 270.0))
}

fn normalize_degrees(value: f64) -> f64 {
    let value = value % 360.0;
    if value < 0.0 {
        value + 360.0
    } else {
        value
    }
}

fn native_output_elapsed_seconds() -> f64 {
    NATIVE_OUTPUT_CLOCK
        .get_or_init(Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// Return elapsed time from the first native frame for this cue.
///
/// The key is supplied by the Rust output boundary and changes whenever a
/// source presents new visual content. Keeping the small epoch cache shared
/// lets the display compositor and NDI compositor begin the same cue from the
/// same monotonic timestamp, without resetting on every playback snapshot.
fn native_scroll_elapsed_seconds(key: &str, now: f64) -> f64 {
    let epochs = NATIVE_SCROLL_EPOCHS.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut epochs) = epochs.lock() else {
        return 0.0;
    };
    if let Some(epoch) = epochs.get_mut(key) {
        epoch.last_used_at = now;
        return (now - epoch.started_at).max(0.0);
    }

    if epochs.len() >= MAX_NATIVE_SCROLL_EPOCHS {
        let oldest_key = epochs
            .iter()
            .min_by(|left, right| {
                left.1
                    .last_used_at
                    .partial_cmp(&right.1.last_used_at)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(key, _)| key.clone());
        if let Some(oldest_key) = oldest_key {
            epochs.remove(&oldest_key);
        }
    }
    epochs.insert(
        key.to_string(),
        ScrollEpoch {
            started_at: now,
            last_used_at: now,
        },
    );
    0.0
}

fn layer_visual_key(value: &Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.to_string().hash(&mut hasher);
    hasher.finish()
}

fn layer_pixel_bounds(
    pixels: &[u8],
    width: usize,
    height: usize,
    replace: bool,
) -> Option<NativeLayerBounds> {
    if replace {
        return (width > 0 && height > 0).then_some(NativeLayerBounds {
            x: 0,
            y: 0,
            width,
            height,
        });
    }
    if width == 0 || height == 0 {
        return None;
    }

    let mut left = width;
    let mut top = height;
    let mut right = 0;
    let mut bottom = 0;
    // Only the two outermost nontransparent pixels on each row affect the bounds.
    for (y, row) in pixels.chunks_exact(width * 4).enumerate() {
        let mut row = row.as_chunks::<4>().0.iter();
        let Some(first) = row.position(|pixel| pixel[3] != 0) else {
            continue;
        };
        let last = row
            .rposition(|pixel| pixel[3] != 0)
            .map_or(first, |offset| first + 1 + offset);
        left = left.min(first);
        top = top.min(y);
        right = right.max(last + 1);
        bottom = y + 1;
    }
    if right > left && bottom > top {
        Some(NativeLayerBounds {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    } else {
        None
    }
}

fn selected_content(content: &Value, keys: &[&str]) -> Value {
    let mut selected = serde_json::Map::new();
    for key in keys {
        if let Some(value) = content.get(*key) {
            selected.insert((*key).to_string(), value.clone());
        }
    }
    Value::Object(selected)
}

fn render_native_layer<F>(
    namespace: &str,
    id: String,
    key_source: Value,
    dynamic_media: bool,
    FrameGeometry {
        width,
        height,
        scroll_elapsed_seconds,
    }: FrameGeometry,
    cache: &mut NativeLayerCache,
    draw: F,
) -> NativeLayerFrame
where
    F: FnOnce(&mut RenderTarget<'_>),
{
    let replace = matches!(id.as_str(), "background-color" | "theme-background");
    let visual_key = layer_visual_key(&key_source);
    let cache_key = (namespace.to_string(), id.clone(), visual_key, width, height);
    if !dynamic_media {
        if let Some(cached) = cache.get_mut(&cache_key) {
            cached.used = true;
            return NativeLayerFrame {
                id,
                visual_key,
                pixels: Arc::clone(&cached.pixels),
                bounds: cached.bounds,
                dynamic_media: false,
                replace,
            };
        }
    }
    let mut pixels = vec![0; width.saturating_mul(height).saturating_mul(4)];
    let mut target = RenderTarget {
        pixels: &mut pixels,
        width,
        height,
        dynamic_media,
        scroll_elapsed_seconds,
    };
    draw(&mut target);
    let dynamic_media = target.dynamic_media;
    let (pixels, bounds) = trim_canvas(pixels, width, height, replace);
    if !dynamic_media {
        cache.retain(|(cached_namespace, cached_id, _, _, _), _| {
            cached_namespace != namespace || cached_id != &id
        });
        cache.insert(
            cache_key,
            CachedLayerPixels {
                pixels: Arc::clone(&pixels),
                bounds,
                video: None,
                used: true,
            },
        );
    }
    NativeLayerFrame {
        id,
        visual_key,
        pixels,
        bounds,
        dynamic_media,
        replace,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_backdrop_dependent_layer<F>(
    backdrop: &[NativeLayerFrame],
    namespace: &str,
    id: String,
    key_source: Value,
    dynamic_media: bool,
    width: usize,
    height: usize,
    scroll_elapsed_seconds: f64,
    cache: &mut NativeLayerCache,
    draw: F,
) -> NativeLayerFrame
where
    F: FnOnce(&mut RenderTarget<'_>),
{
    let backdrop_key = backdrop
        .iter()
        .map(|layer| (&layer.id, layer.visual_key, layer.dynamic_media))
        .collect::<Vec<_>>();
    let visual_key = layer_visual_key(&json!({
        "backdrop": backdrop_key,
        "layer": key_source,
    }));
    let dynamic_media = dynamic_media || backdrop.iter().any(|layer| layer.dynamic_media);
    let cache_key = (namespace.to_string(), id.clone(), visual_key, width, height);
    if !dynamic_media {
        if let Some(cached) = cache.get_mut(&cache_key) {
            cached.used = true;
            return NativeLayerFrame {
                id,
                visual_key,
                pixels: Arc::clone(&cached.pixels),
                bounds: cached.bounds,
                dynamic_media: false,
                replace: true,
            };
        }
    }

    let mut pixels = NativeLayeredFrame {
        width,
        height,
        layers: backdrop.to_vec(),
        dynamic_media,
    }
    .flatten()
    .pixels;
    let mut target = RenderTarget {
        pixels: &mut pixels,
        width,
        height,
        dynamic_media,
        scroll_elapsed_seconds,
    };
    draw(&mut target);
    let dynamic_media = target.dynamic_media;
    let (pixels, bounds) = trim_canvas(pixels, width, height, true);
    if !dynamic_media {
        cache.retain(|(cached_namespace, cached_id, _, _, _), _| {
            cached_namespace != namespace || cached_id != &id
        });
        cache.insert(
            cache_key,
            CachedLayerPixels {
                pixels: Arc::clone(&pixels),
                bounds,
                video: None,
                used: true,
            },
        );
    }
    NativeLayerFrame {
        id,
        visual_key,
        pixels,
        bounds,
        dynamic_media,
        replace: true,
    }
}

fn scene_layer_key_source(
    slide: &SceneSlide,
    scene_layer: &SceneLayer,
    fallback: &str,
    linked_text_context: &Value,
    use_presentation_text: bool,
) -> Value {
    let layer = if scene_layer.kind == SceneLayerKind::Text || scene_layer.text_layer {
        json!({
            "source": scene_layer.source,
            "fallback": fallback,
            "linkedTextContext": linked_text_context,
            "presentationText": use_presentation_text,
            // Text that appears without an effect reads its visible paragraphs from the build step.
            "textRevealStep": scene_layer.source.get("textReveal").and(slide.source.get("buildStep")),
        })
    } else {
        Value::Object(scene_layer.source.clone())
    };
    json!({
        "slideCanvas": { "width": slide.width, "height": slide.height },
        "slideTextStyle": slide.source.get("textStyle"),
        "objectLinkDependencies": if scene_layer.source.get("fillType").and_then(Value::as_str) == Some("slide-object")
            || merged_text_style(&slide.source, &scene_layer.source).get("linkedTextSource").and_then(Value::as_str) == Some("Object") {
                json!({"layers": slide.source.get("layers"), "fallback": fallback, "presentationText": use_presentation_text})
            } else { Value::Null },
        "dataFillContext": if matches!(scene_layer.source.get("fillType").and_then(Value::as_str), Some("slide-object" | "group-color" | "label-color" | "capture-status-color" | "video-input" | "current-slide-image" | "next-slide-image" | "screen-preview" | "chord-chart")) { Some(linked_text_context) } else { None },
        "layer": layer,
    })
}

fn scene_layer_uses_backdrop(slide: &SceneSlide, layer: &SceneLayer) -> bool {
    if layer.source.get("fillType").and_then(Value::as_str) == Some("background-effect") {
        return true;
    }
    text_layer_uses_backdrop(slide, layer)
}

fn text_layer_uses_backdrop(slide: &SceneSlide, layer: &SceneLayer) -> bool {
    if layer.kind != SceneLayerKind::Text && !layer.text_layer {
        return false;
    }
    merged_text_style(&slide.source, &layer.source)
        .get("textFillMode")
        .and_then(Value::as_str)
        .is_some_and(|mode| {
            mode.eq_ignore_ascii_case("Text Cut Out")
                || mode.eq_ignore_ascii_case("Background Invert")
                || mode.eq_ignore_ascii_case("Background Blur")
        })
}

fn apply_object_build_visual(
    layer: &mut NativeLayerFrame,
    visual: &native_object_builds::BuildVisual,
    beneath: &[NativeLayerFrame],
    width: usize,
    height: usize,
    text_effect_rendered: bool,
) {
    if visual.active {
        layer.dynamic_media = true;
    }
    native_object_effects::apply(
        layer,
        &visual.effects,
        beneath,
        width,
        height,
        text_effect_rendered,
    );
}

fn text_build_animation(
    effects: &[native_object_builds::BuildEffect],
) -> Option<crate::native_text_animation::TextAnimation> {
    effects.iter().rev().find_map(|effect| {
        crate::native_text_animation::TextAnimation::from_transition(
            &effect.transition,
            effect.progress,
            effect.outgoing,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_text_reveal_child_effects(
    layer: &mut NativeLayerFrame,
    reveal: &native_object_builds::TextRevealVisual,
    layer_key: &Value,
    namespace: &str,
    id_prefix: &str,
    slide: &SceneSlide,
    scene_layer: &SceneLayer,
    fallback: &str,
    linked_text_context: &Value,
    width: usize,
    height: usize,
    scroll_elapsed_seconds: f64,
    renderer: &mut NativeRenderRuntime,
    cache: &mut NativeLayerCache,
    beneath: &[NativeLayerFrame],
) {
    for (child_index, effects) in &reveal.child_effects {
        let animation = text_build_animation(effects);
        let mut isolated = reveal.clone();
        isolated.child_opacities.clear();
        isolated.child_opacities.insert(*child_index, 1.0);
        isolated.child_effects.clear();
        isolated.isolated_child = Some(*child_index);
        let key_source = json!({
            "base": layer_key,
            "textRevealVisual": isolated.cache_value(),
            "textAnimation": animation.map(|animation| animation.visible_progress()),
        });
        let id = format!("{id_prefix}-text-child-{child_index}");
        let draw = |target: &mut RenderTarget<'_>| {
            let previous = std::mem::replace(&mut renderer.text_animation, animation);
            draw_scene_layer(
                target,
                slide,
                scene_layer,
                fallback,
                linked_text_context,
                true,
                false,
                renderer,
                Some(&isolated),
            );
            renderer.text_animation = previous;
        };

        if text_layer_uses_backdrop(slide, scene_layer) {
            let mut backdrop = beneath.to_vec();
            backdrop.push(layer.clone());
            let mut child = render_backdrop_dependent_layer(
                &backdrop,
                namespace,
                id,
                key_source,
                true,
                width,
                height,
                scroll_elapsed_seconds,
                cache,
                draw,
            );
            native_object_effects::apply(
                &mut child,
                effects,
                &backdrop,
                width,
                height,
                animation.is_some(),
            );
            *layer = child;
        } else {
            let mut child = render_native_layer(
                namespace,
                id,
                key_source,
                true,
                FrameGeometry {
                    width,
                    height,
                    scroll_elapsed_seconds,
                },
                cache,
                draw,
            );
            native_object_effects::apply(
                &mut child,
                effects,
                &[],
                width,
                height,
                animation.is_some(),
            );
            let mut hasher = DefaultHasher::new();
            layer.visual_key.hash(&mut hasher);
            child.visual_key.hash(&mut hasher);
            let combined = NativeLayeredFrame {
                width,
                height,
                layers: vec![layer.clone(), child.clone()],
                dynamic_media: true,
            }
            .flatten();
            (layer.pixels, layer.bounds) =
                trim_canvas(combined.pixels, width, height, layer.replace);
            layer.visual_key = hasher.finish();
            layer.dynamic_media = true;
        }
    }
}

fn compose_layered_frame(
    namespace: &str,
    content: &Value,
    FrameGeometry {
        width,
        height,
        scroll_elapsed_seconds,
    }: FrameGeometry,
    media_download_pending: bool,
    FrameResources {
        renderer,
        background_image_cache,
        cache,
    }: FrameResources<'_>,
    SlideVisuals {
        build_visuals,
        live_theme_slide,
    }: SlideVisuals<'_>,
) -> Vec<NativeLayerFrame> {
    let mut layers = Vec::new();
    let background = content
        .get("backgroundCss")
        .filter(|value| value.as_str().is_some_and(|value| !value.trim().is_empty()))
        .or_else(|| content.get("background"))
        .and_then(background_css)
        .unwrap_or_else(|| "#000000".to_string());
    layers.push(render_native_layer(
        namespace,
        "background-color".to_string(),
        Value::String(background.clone()),
        false,
        FrameGeometry {
            width,
            height,
            scroll_elapsed_seconds,
        },
        cache,
        |target| paint_css_background(target.pixels, width, height, &background),
    ));

    let video_input = video_input_layer(content);
    let push_video_input = |behavior,
                            layers: &mut Vec<NativeLayerFrame>,
                            renderer: &mut NativeRenderRuntime,
                            cache: &mut NativeLayerCache| {
        if let Some((placement, slide)) = &video_input {
            if *placement == behavior {
                push_scene_layers(
                    layers,
                    "video-input",
                    namespace,
                    slide,
                    "",
                    &Value::Null,
                    false,
                    width,
                    height,
                    scroll_elapsed_seconds,
                    media_download_pending,
                    renderer,
                    cache,
                );
            }
        }
    };
    push_video_input("video-input", &mut layers, renderer, cache);
    let media_is_foreground = content
        .get("backgroundBehavior")
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case("foreground"));
    if !media_is_foreground {
        push_background_media_layer(
            &mut layers,
            "background-media",
            namespace,
            content,
            width,
            height,
            scroll_elapsed_seconds,
            media_download_pending,
            renderer,
            background_image_cache,
            cache,
        );
    }

    push_video_input("background", &mut layers, renderer, cache);

    let text = content
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| content.get("title").and_then(Value::as_str))
        .unwrap_or_default();
    let linked_text_context = content.get("linkedTextContext").unwrap_or(&Value::Null);
    let parsed_theme_slide = if live_theme_slide.is_none() {
        content
            .get("presentationThemeSlide")
            .and_then(|value| parse_scene_slide(value).ok())
            .map(|slide| object_transform::fit_slide(slide, width, height))
    } else {
        None
    };
    let theme_slide = live_theme_slide.or(parsed_theme_slide.as_ref());
    if let Some(slide) = theme_slide.as_ref() {
        if slide
            .source
            .get("backgroundEnabled")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        {
            if let Some(background) = slide.source.get("background").and_then(background_css) {
                layers.push(render_native_layer(
                    namespace,
                    "theme-background".to_string(),
                    Value::String(background.clone()),
                    false,
                    FrameGeometry {
                        width,
                        height,
                        scroll_elapsed_seconds,
                    },
                    cache,
                    |target| paint_css_background(target.pixels, width, height, &background),
                ));
            }
        }
    }
    if media_is_foreground {
        push_background_media_layer(
            &mut layers,
            "foreground-media",
            namespace,
            content,
            width,
            height,
            scroll_elapsed_seconds,
            media_download_pending,
            renderer,
            background_image_cache,
            cache,
        );
    }

    let projection_start = layers.len();
    let mut rendered_theme_text = false;
    if let Some(slide) = theme_slide.as_ref() {
        // The running build group: its name, effects and first layer.
        let mut group: Option<(&str, &[native_object_builds::BuildEffect], usize)> = None;
        for (index, scene_layer) in slide.layers.iter().enumerate() {
            rendered_theme_text |=
                scene_layer.kind == SceneLayerKind::Text || scene_layer.text_layer;
            let build_visual = build_visuals.and_then(|visuals| visuals.get(index));
            if build_visual.is_some_and(|visual| !visual.visible) {
                continue;
            }
            let own_group = build_visual
                .filter(|visual| !visual.effects.is_empty())
                .and_then(|visual| {
                    let name = scene_layer.source.get("buildGroup")?.as_str()?;
                    Some((name, visual.effects.as_slice()))
                });
            if let Some((name, effects, first)) = group {
                if own_group != Some((name, effects)) {
                    native_object_effects::apply_group(&mut layers, first, effects, width, height);
                    group = None;
                }
            }
            if let (None, Some((name, effects))) = (group, own_group) {
                group = Some((name, effects, layers.len()));
            }
            let text_reveal_visual = build_visual.and_then(|visual| visual.text_reveal.as_ref());
            let animation = build_visual
                .filter(|_| own_group.is_none())
                .filter(|_| scene_layer.text_layer || scene_layer.kind == SceneLayerKind::Text)
                .and_then(|visual| text_build_animation(&visual.effects));
            let mut key_source =
                scene_layer_key_source(slide, scene_layer, text, linked_text_context, true);
            if let Some(reveal) = text_reveal_visual {
                key_source = json!({
                    "layer": key_source,
                    "textRevealVisual": reveal.cache_value(),
                });
            }
            let child_layer_key = key_source.clone();
            if let Some(animation) = animation {
                key_source = json!({
                    "layer": key_source,
                    "textAnimation": animation.visible_progress(),
                });
            }
            let dynamic = (!renderer.static_images
                && content_requires_continuous_render(&key_source))
                || animation.is_some()
                || text_reveal_visual.is_some_and(|visual| visual.active || visual.pending)
                || (media_download_pending && contains_media_source(&key_source));
            let id = format!("theme-layer-{index}");
            let draw = |target: &mut RenderTarget<'_>| {
                let previous = std::mem::replace(&mut renderer.text_animation, animation);
                draw_scene_layer(
                    target,
                    slide,
                    scene_layer,
                    text,
                    linked_text_context,
                    true,
                    true,
                    renderer,
                    text_reveal_visual,
                );
                renderer.text_animation = previous;
            };
            let layer = if scene_layer_uses_backdrop(slide, scene_layer) {
                render_backdrop_dependent_layer(
                    &layers,
                    namespace,
                    id,
                    key_source,
                    dynamic,
                    width,
                    height,
                    scroll_elapsed_seconds,
                    cache,
                    draw,
                )
            } else {
                render_native_layer(
                    namespace,
                    id,
                    key_source,
                    dynamic,
                    FrameGeometry {
                        width,
                        height,
                        scroll_elapsed_seconds,
                    },
                    cache,
                    draw,
                )
            };
            let mut layer = layer;
            if let Some(reveal) =
                text_reveal_visual.filter(|reveal| !reveal.child_effects.is_empty())
            {
                apply_text_reveal_child_effects(
                    &mut layer,
                    reveal,
                    &child_layer_key,
                    namespace,
                    &format!("theme-layer-{index}"),
                    slide,
                    scene_layer,
                    text,
                    linked_text_context,
                    width,
                    height,
                    scroll_elapsed_seconds,
                    renderer,
                    cache,
                    &layers,
                );
            }
            if let Some(visual) = build_visual.filter(|_| own_group.is_none()) {
                apply_object_build_visual(
                    &mut layer,
                    visual,
                    &layers,
                    width,
                    height,
                    animation.is_some(),
                );
            }
            layers.push(layer);
        }
        if let Some((_, effects, first)) = group {
            native_object_effects::apply_group(&mut layers, first, effects, width, height);
        }
    }
    if !rendered_theme_text && !theme_slide.is_some_and(suppresses_text_fallback) {
        let key_source = json!({ "text": text });
        layers.push(render_native_layer(
            namespace,
            "fallback-text".to_string(),
            key_source,
            false,
            FrameGeometry {
                width,
                height,
                scroll_elapsed_seconds,
            },
            cache,
            |target| draw_fallback_text(target.pixels, width, height, text, renderer),
        ));
    }

    if content["backgroundMotionDesign"]["studio"]["projectSlide"] == true
        && layers.len() > projection_start
    {
        let background = NativeLayeredFrame {
            width,
            height,
            layers: layers[..projection_start].to_vec(),
            dynamic_media: true,
        }
        .flatten();
        let mut scene = NativeLayeredFrame {
            width,
            height,
            layers: layers.clone(),
            dynamic_media: true,
        }
        .flatten();
        project_slide(&mut scene.pixels, &background.pixels, width, height);
        layers.clear();
        layers.push(NativeLayerFrame {
            id: "projected-slide".into(),
            visual_key: layer_visual_key(&content["backgroundSelectionId"]),
            pixels: Arc::new(scene.pixels),
            bounds: layer_pixel_bounds(&[], width, height, true),
            dynamic_media: true,
            replace: true,
        });
    }
    push_video_input("foreground", &mut layers, renderer, cache);

    if let Some(slide) = content
        .get("ccliSlide")
        .and_then(|value| parse_scene_slide(value).ok())
    {
        push_scene_layers(
            &mut layers,
            "ccli",
            namespace,
            &slide,
            "",
            linked_text_context,
            false,
            width,
            height,
            scroll_elapsed_seconds,
            media_download_pending,
            renderer,
            cache,
        );
    }

    let look_layers = content.get("lookLayers").and_then(Value::as_object);
    if let Some(overlay) = content
        .get("announcementOverlay")
        .filter(|value| value.is_object())
    {
        let mut announcement = compose_layered_frame(
            &format!("{namespace}:announcement"),
            overlay,
            FrameGeometry {
                width,
                height,
                scroll_elapsed_seconds,
            },
            media_download_pending,
            FrameResources {
                renderer,
                background_image_cache,
                cache,
            },
            SlideVisuals {
                build_visuals: None,
                live_theme_slide: None,
            },
        );
        announcement.retain(|layer| layer.id != "background-color");
        for layer in &mut announcement {
            layer.id = format!("announcement-{}", layer.id);
            layer.replace = false;
        }
        layers.extend(announcement);
    }
    if look_layers
        .and_then(|value| value.get("props"))
        .and_then(Value::as_bool)
        != Some(false)
    {
        if let Some(prop_slides) = content.get("propSlides").and_then(Value::as_array) {
            for (slide_index, slide) in prop_slides
                .iter()
                .filter_map(|value| parse_scene_slide(value).ok())
                .enumerate()
            {
                push_scene_layers(
                    &mut layers,
                    &format!("prop-{slide_index}"),
                    namespace,
                    &slide,
                    "",
                    linked_text_context,
                    false,
                    width,
                    height,
                    scroll_elapsed_seconds,
                    media_download_pending,
                    renderer,
                    cache,
                );
            }
        }
    }
    if let Some(stage) = content
        .get("stageSlide")
        .and_then(|value| parse_scene_slide(value).ok())
    {
        push_scene_layers(
            &mut layers,
            "stage",
            namespace,
            &stage,
            "",
            linked_text_context,
            false,
            width,
            height,
            scroll_elapsed_seconds,
            media_download_pending,
            renderer,
            cache,
        );
    }
    if let Some(mask) = content
        .get("maskSlide")
        .and_then(|value| parse_scene_slide(value).ok())
    {
        push_scene_layers(
            &mut layers,
            "mask",
            namespace,
            &mask,
            "",
            &Value::Null,
            false,
            width,
            height,
            scroll_elapsed_seconds,
            media_download_pending,
            renderer,
            cache,
        );
    }

    let message = content
        .get("messageText")
        .and_then(Value::as_str)
        .or_else(|| {
            content
                .get("stageMessage")
                .and_then(Value::as_object)
                .and_then(|value| value.get("text"))
                .and_then(Value::as_str)
        })
        .unwrap_or_default();
    if !message.trim().is_empty() && (message != text || content.get("messageSlide").is_some()) {
        if let Some(slide) = content
            .get("messageSlide")
            .and_then(|value| parse_scene_slide(value).ok())
        {
            push_scene_layers(
                &mut layers,
                "message",
                namespace,
                &slide,
                message,
                linked_text_context,
                true,
                width,
                height,
                scroll_elapsed_seconds,
                media_download_pending,
                renderer,
                cache,
            );
        } else {
            layers.push(render_native_layer(
                namespace,
                "message".to_string(),
                Value::String(message.to_string()),
                false,
                FrameGeometry {
                    width,
                    height,
                    scroll_elapsed_seconds,
                },
                cache,
                |target| draw_fallback_text(target.pixels, width, height, message, renderer),
            ));
        }
    }
    layers
}

#[allow(clippy::too_many_arguments)]
fn push_background_media_layer(
    layers: &mut Vec<NativeLayerFrame>,
    id: &str,
    namespace: &str,
    content: &Value,
    width: usize,
    height: usize,
    scroll_elapsed_seconds: f64,
    media_download_pending: bool,
    renderer: &mut NativeRenderRuntime,
    background_image_cache: &mut VecDeque<CachedBackgroundImage>,
    cache: &mut NativeLayerCache,
) {
    if !content
        .get("backgroundMediaType")
        .and_then(Value::as_str)
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("image") || value.eq_ignore_ascii_case("video")
        })
    {
        return;
    }
    let key_source = selected_content(
        content,
        &[
            "backgroundMediaType",
            "backgroundMotionDesign",
            "backgroundSelectionId",
            "backgroundMediaPath",
            "backgroundMediaUrl",
            "backgroundPlaybackState",
            "backgroundEndBehavior",
            "backgroundScale",
            "backgroundMediaTransform",
            "backgroundDesaturate",
            "backgroundEffects",
            "backgroundBrightness",
            "backgroundContrast",
            "backgroundHue",
            "backgroundSaturation",
        ],
    );
    if let Some(design) = content
        .get("backgroundMotionDesign")
        .filter(|_| !renderer.static_images && crate::motion_background::live_shader_ready())
    {
        let layer = live_background_layer(content, design, (width, height), &renderer.output);
        let (pixels, bounds) =
            layer.map_or_else(Default::default, |layer| (layer.pixels, layer.bounds));
        layers.push(NativeLayerFrame {
            id: id.to_string(),
            visual_key: layer_visual_key(&key_source),
            pixels,
            bounds,
            dynamic_media: true,
            replace: false,
        });
        return;
    }
    let geometry = FrameGeometry {
        width,
        height,
        scroll_elapsed_seconds,
    };
    if let Some(picture) = background_video_picture(content, renderer) {
        let mut look = key_source.clone();
        look["backgroundPlaybackState"] = json!(native_fill_playback::background_end_look(content));
        let cache_key = (
            namespace.to_string(),
            id.to_string(),
            layer_visual_key(&look),
            width,
            height,
        );
        if let Some(layer) = unchanged_video_layer(cache, &cache_key, &picture) {
            layers.push(layer);
            return;
        }
        let layer = render_native_layer(
            namespace,
            id.to_string(),
            key_source,
            true,
            geometry,
            cache,
            |target| {
                paint_background_media(
                    target,
                    content,
                    renderer,
                    background_image_cache,
                    None,
                    Some(Arc::clone(&picture)),
                )
            },
        );
        keep_video_layer(cache, cache_key, picture, &layer);
        layers.push(layer);
        return;
    }
    let dynamic = (!renderer.static_images && content_requires_continuous_render(&key_source))
        || (media_download_pending && contains_media_source(&key_source));
    layers.push(render_native_layer(
        namespace,
        id.to_string(),
        key_source,
        dynamic,
        geometry,
        cache,
        |target| {
            paint_background_media(
                target,
                content,
                renderer,
                background_image_cache,
                None,
                None,
            )
        },
    ));
}

/// The layer drawn earlier from this same picture.
fn unchanged_video_layer(
    cache: &mut NativeLayerCache,
    key: &NativeLayerCacheKey,
    picture: &Arc<DynamicImage>,
) -> Option<NativeLayerFrame> {
    let cached = cache.get_mut(key)?;
    let (shown, visual_key) = cached.video.as_ref()?;
    if !Arc::ptr_eq(shown, picture) {
        return None;
    }
    cached.used = true;
    Some(NativeLayerFrame {
        id: key.1.clone(),
        visual_key: *visual_key,
        pixels: Arc::clone(&cached.pixels),
        bounds: cached.bounds,
        dynamic_media: true,
        replace: false,
    })
}

fn keep_video_layer(
    cache: &mut NativeLayerCache,
    key: NativeLayerCacheKey,
    picture: Arc<DynamicImage>,
    layer: &NativeLayerFrame,
) {
    cache.insert(
        key,
        CachedLayerPixels {
            pixels: Arc::clone(&layer.pixels),
            bounds: layer.bounds,
            video: Some((picture, layer.visual_key)),
            used: true,
        },
    );
}

fn effects_animate(effects: Option<&Value>) -> bool {
    effects.is_some_and(|effects| {
        crate::native_media_effects::resolve_chain(effects)
            .map_or(true, |chain| chain.iter().any(|effect| effect.animates()))
    })
}

/// The current picture of a live background video whose look only changes with that picture.
fn background_video_picture(
    content: &Value,
    renderer: &mut NativeRenderRuntime,
) -> Option<Arc<DynamicImage>> {
    if renderer.static_images
        || content.get("backgroundMotionDesign").is_some()
        || !content["backgroundMediaType"]
            .as_str()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("video"))
        || effects_animate(content.get("backgroundEffects"))
    {
        return None;
    }
    let path = content
        .get("backgroundMediaPath")
        .or_else(|| content.get("backgroundMediaUrl"))
        .and_then(local_media_path)?;
    background_video_frame(content, renderer, &path, None)
}

fn background_video_frame(
    content: &Value,
    renderer: &mut NativeRenderRuntime,
    path: &Path,
    outgoing_elapsed: Option<f64>,
) -> Option<Arc<DynamicImage>> {
    let playback = content
        .get("backgroundPlaybackState")
        .and_then(Value::as_object);
    let decoding = VideoDecoding {
        hardware_disabled: content["backgroundMediaHardwareDecoding"] == "disabled",
        turned: quarter_turned(content["backgroundMediaTransform"].get("mediaRotation")),
    };
    match outgoing_elapsed {
        Some(elapsed) => renderer.outgoing_video_frame(path, playback, decoding, elapsed),
        None => renderer.video_frame_with_clock(path, playback, decoding),
    }
    .ok()
    .flatten()
}

#[allow(clippy::too_many_arguments)]
fn push_scene_layers(
    layers: &mut Vec<NativeLayerFrame>,
    id_prefix: &str,
    namespace: &str,
    slide: &SceneSlide,
    fallback: &str,
    linked_text_context: &Value,
    use_presentation_text: bool,
    width: usize,
    height: usize,
    scroll_elapsed_seconds: f64,
    media_download_pending: bool,
    renderer: &mut NativeRenderRuntime,
    cache: &mut NativeLayerCache,
) {
    for (index, scene_layer) in slide.layers.iter().enumerate() {
        let key_source = scene_layer_key_source(
            slide,
            scene_layer,
            fallback,
            linked_text_context,
            use_presentation_text,
        );
        let dynamic = id_prefix == "video-input"
            || (!renderer.static_images && content_requires_continuous_render(&key_source))
            || (media_download_pending && contains_media_source(&key_source));
        let id = format!("{id_prefix}-layer-{index}");
        // Outputs draw more often than most cameras deliver, so the same picture comes by repeatedly.
        let live = (id_prefix == "video-input"
            && !effects_animate(scene_layer.source.get("mediaEffects")))
        .then(|| live_input_frame(&scene_layer.source, renderer))
        .flatten()
        .map(|picture| {
            let look = layer_visual_key(&key_source);
            let key = (namespace.to_string(), id.clone(), look, width, height);
            (key, picture)
        });
        if let Some(layer) = live
            .as_ref()
            .and_then(|(key, picture)| unchanged_video_layer(cache, key, picture))
        {
            layers.push(layer);
            continue;
        }
        let draw = |target: &mut RenderTarget<'_>| {
            draw_scene_layer(
                target,
                slide,
                scene_layer,
                fallback,
                linked_text_context,
                use_presentation_text,
                true,
                renderer,
                None,
            );
        };
        let layer = if scene_layer_uses_backdrop(slide, scene_layer) {
            render_backdrop_dependent_layer(
                layers,
                namespace,
                id,
                key_source,
                dynamic,
                width,
                height,
                scroll_elapsed_seconds,
                cache,
                draw,
            )
        } else {
            render_native_layer(
                namespace,
                id,
                key_source,
                dynamic,
                FrameGeometry {
                    width,
                    height,
                    scroll_elapsed_seconds,
                },
                cache,
                draw,
            )
        };
        if let Some((key, picture)) = live {
            keep_video_layer(cache, key, picture, &layer);
        }
        layers.push(layer);
    }
}

fn video_input_layer(content: &Value) -> Option<(&str, SceneSlide)> {
    if video_input_pending(content) {
        return None;
    }
    let source = content.get("videoInputSlide")?;
    let slide = parse_scene_slide(source).ok()?;
    let placement = source["videoInputBehavior"]
        .as_str()
        .unwrap_or("video-input");
    Some((placement, slide))
}

/// The previous media stays up until the delay of the taken picture is over.
fn picture_delayed(content: &Value) -> bool {
    content["backgroundMediaType"] == "image"
        && content["backgroundVisibleAtMs"]
            .as_u64()
            .is_some_and(|visible| visible > crate::output_playback::unix_time_millis())
}

fn video_input_pending(content: &Value) -> bool {
    content["videoInputSlide"]["videoInputVisibleAtMs"]
        .as_u64()
        .is_some_and(|visible| visible > crate::output_playback::unix_time_millis())
}

// Warp the slide contribution only. Later overlays retain their original coordinates.
fn project_slide(pixels: &mut [u8], surface: &[u8], width: usize, height: usize) {
    if width == 0 || height == 0 {
        return;
    }
    let original = pixels.to_vec();
    let offset = |x: usize, y: usize| (y * width + x) * 4;
    let value = |at: usize| f32::from(surface[at].max(surface[at + 1]).max(surface[at + 2])) / 255.;
    let reach = (width / 200).max(1);
    for y in 0..height {
        for x in 0..width {
            let at = offset(x, y);
            let light = value(at);
            let slope = value(offset((x + reach).min(width - 1), y))
                - value(offset(x.saturating_sub(reach), y));
            let u = (x as f32 + slope * width as f32 * 0.012)
                .round()
                .clamp(0., (width - 1) as f32) as usize;
            let v = (y as f32 + (light - 0.5) * height as f32 * 0.009)
                .round()
                .clamp(0., (height - 1) as f32) as usize;
            let src = offset(u, v);
            for c in 0..3 {
                let delta = f32::from(original[src + c]) - f32::from(surface[src + c]);
                pixels[at + c] = (f32::from(surface[at + c]) + delta * (0.52 + 0.48 * light))
                    .round()
                    .clamp(0., 255.) as u8;
            }
        }
    }
}

fn compose_frame(
    output: &mut RenderTarget,
    content: &Value,
    renderer: &mut NativeRenderRuntime,
    background_image_cache: &mut VecDeque<CachedBackgroundImage>,
) {
    output.dynamic_media = content.get("backgroundMotionDesign").is_some()
        || content_has_capture_fill(content)
        || content_has_video(content)
        || content_has_dynamic_linked_text(content)
        || content_has_scrolling_text(content, output.scroll_elapsed_seconds);
    let background = content
        .get("backgroundCss")
        .filter(|value| value.as_str().is_some_and(|value| !value.trim().is_empty()))
        .or_else(|| content.get("background"))
        .and_then(background_css)
        .unwrap_or_else(|| "#000000".to_string());
    paint_css_background(output.pixels, output.width, output.height, &background);

    let video_input = video_input_layer(content);
    let draw_video_input =
        |behavior, output: &mut RenderTarget, renderer: &mut NativeRenderRuntime| {
            if let Some((placement, slide)) = &video_input {
                if *placement == behavior {
                    draw_scene_slide(output, slide, "", &Value::Null, false, renderer);
                }
            }
        };
    draw_video_input("video-input", output, renderer);
    let media_is_foreground = content
        .get("backgroundBehavior")
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case("foreground"));
    if !media_is_foreground {
        paint_background_media(
            output,
            content,
            renderer,
            background_image_cache,
            None,
            None,
        );
    }

    draw_video_input("background", output, renderer);

    let text = content
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| content.get("title").and_then(Value::as_str))
        .unwrap_or_default();
    let linked_text_context = content.get("linkedTextContext").unwrap_or(&Value::Null);

    let theme_slide = content
        .get("presentationThemeSlide")
        .and_then(|value| parse_scene_slide(value).ok())
        .map(|slide| object_transform::fit_slide(slide, output.width, output.height));

    // A theme slide's background sits above a background media layer in the
    // renderer's layer order. Keep that ordering for native NDI frames too.
    if let Some(slide) = theme_slide.as_ref() {
        if slide
            .source
            .get("backgroundEnabled")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        {
            if let Some(background) = slide.source.get("background").and_then(background_css) {
                paint_css_background(output.pixels, output.width, output.height, &background);
            }
        }
    }

    // Foreground background media sits above the theme background but below
    // every normalized theme layer, matching ProgramThemeSlide's layer order.
    if media_is_foreground {
        paint_background_media(
            output,
            content,
            renderer,
            background_image_cache,
            None,
            None,
        );
    }

    let surface = (content["backgroundMotionDesign"]["studio"]["projectSlide"] == true)
        .then(|| output.pixels.to_vec());
    let rendered_theme_text = theme_slide
        .as_ref()
        .map(|slide| draw_scene_slide(output, slide, text, linked_text_context, true, renderer))
        .unwrap_or(false);
    if !rendered_theme_text && !theme_slide.as_ref().is_some_and(suppresses_text_fallback) {
        draw_fallback_text(output.pixels, output.width, output.height, text, renderer);
    }

    if let Some(surface) = surface {
        project_slide(output.pixels, &surface, output.width, output.height);
    }
    draw_video_input("foreground", output, renderer);

    if let Some(slide) = content
        .get("ccliSlide")
        .and_then(|value| parse_scene_slide(value).ok())
    {
        draw_scene_slide(output, &slide, "", linked_text_context, false, renderer);
    }

    let look_layers = content.get("lookLayers").and_then(Value::as_object);
    if let Some(overlay) = content
        .get("announcementOverlay")
        .filter(|value| value.is_object())
    {
        let mut pixels = vec![0; output.pixels.len()];
        let mut target = RenderTarget {
            pixels: &mut pixels,
            width: output.width,
            height: output.height,
            dynamic_media: false,
            scroll_elapsed_seconds: output.scroll_elapsed_seconds,
        };
        compose_frame(&mut target, overlay, renderer, background_image_cache);
        output.dynamic_media |= target.dynamic_media;
        for (index, &source) in pixels.as_chunks::<4>().0.iter().enumerate() {
            if source[3] != 0 {
                blend_pixel(
                    output.pixels,
                    output.width,
                    index % output.width,
                    index / output.width,
                    source,
                    1.0,
                );
            }
        }
    }
    if look_layers
        .and_then(|layers| layers.get("props"))
        .and_then(Value::as_bool)
        != Some(false)
    {
        if let Some(prop_slides) = content.get("propSlides").and_then(Value::as_array) {
            for slide in prop_slides
                .iter()
                .filter_map(|value| parse_scene_slide(value).ok())
            {
                draw_scene_slide(output, &slide, "", linked_text_context, false, renderer);
            }
        }
    }

    if let Some(stage) = content
        .get("stageSlide")
        .and_then(|value| parse_scene_slide(value).ok())
    {
        draw_scene_slide(output, &stage, "", linked_text_context, false, renderer);
    }

    if let Some(mask) = content
        .get("maskSlide")
        .and_then(|value| parse_scene_slide(value).ok())
    {
        draw_scene_slide(output, &mask, "", &Value::Null, false, renderer);
    }

    let message = content
        .get("messageText")
        .and_then(Value::as_str)
        .or_else(|| {
            content
                .get("stageMessage")
                .and_then(Value::as_object)
                .and_then(|value| value.get("text"))
                .and_then(Value::as_str)
        })
        .unwrap_or_default();
    if !message.trim().is_empty() && (message != text || content.get("messageSlide").is_some()) {
        if let Some(slide) = content
            .get("messageSlide")
            .and_then(|value| parse_scene_slide(value).ok())
        {
            draw_scene_slide(output, &slide, message, linked_text_context, true, renderer);
        } else {
            draw_fallback_text(
                output.pixels,
                output.width,
                output.height,
                message,
                renderer,
            );
        }
    }
}

fn content_has_video(value: &Value) -> bool {
    match value {
        Value::Object(object) => {
            let direct_video = ["backgroundMediaType", "mediaType", "mediaFillType", "type"]
                .into_iter()
                .filter_map(|key| object.get(key))
                .filter_map(Value::as_str)
                .any(|value| value.eq_ignore_ascii_case("video"));
            let text_media_video = object
                .get("mediaFillSourcePath")
                .or_else(|| object.get("mediaFillUrl"))
                .and_then(Value::as_str)
                .is_some_and(is_video_media_path);
            direct_video
                || matches!(
                    object.get("fillType").and_then(Value::as_str),
                    Some("ndi" | "web")
                )
                || text_media_video
                || object.values().any(content_has_video)
        }
        Value::Array(values) => values.iter().any(content_has_video),
        _ => false,
    }
}

fn contains_media_source(value: &Value) -> bool {
    const SOURCE_KEYS: &[&str] = &[
        "backgroundMediaPath",
        "backgroundMediaUrl",
        "sourcePath",
        "mediaSourcePath",
        "mediaPath",
        "mediaUrl",
        "sourceUrl",
        "mediaFillSourcePath",
        "mediaFillUrl",
    ];
    match value {
        Value::Object(object) => {
            object.iter().any(|(key, value)| {
                SOURCE_KEYS.contains(&key.as_str())
                    && value
                        .as_str()
                        .is_some_and(|source| !source.trim().is_empty())
            }) || object.values().any(contains_media_source)
        }
        Value::Array(values) => values.iter().any(contains_media_source),
        _ => false,
    }
}

pub fn content_requires_continuous_render(value: &Value) -> bool {
    if let Some(pattern) = value.get("testPattern").filter(|p| !p.is_null()) {
        return crate::test_pattern::is_animated(pattern);
    }
    value.get("backgroundMotionDesign").is_some()
        || content_has_capture_fill(value)
        || content_has_video(value)
        || content_has_dynamic_linked_text(value)
        || content_has_scrolling_text(value, 0.0)
}

/// True when offline prerendering could bypass a live object effect or delay.
pub(crate) fn object_builds_require_live_composition(value: &Value) -> bool {
    if !value
        .get("objectBuildEntryKey")
        .and_then(Value::as_str)
        .is_some_and(|key| !key.trim().is_empty())
    {
        return false;
    }
    let Some(slide) = value.get("presentationThemeSlide") else {
        return false;
    };
    if slide.get("ignoreBuilds").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    slide
        .get("layers")
        .and_then(Value::as_array)
        .is_some_and(|layers| {
            layers.iter().any(|layer| {
                if layer.get("hidden").and_then(Value::as_bool) == Some(true) {
                    return false;
                }
                ["build", "buildOut"].iter().any(|field| {
                    let Some(build) = layer.get(*field).and_then(Value::as_object) else {
                        return false;
                    };
                    let Some(step_value) = build.get("step") else {
                        return false;
                    };
                    let Some(step) = step_value.as_f64() else {
                        return true;
                    };
                    if !step.is_finite()
                        || step < 0.0
                        || step.fract() != 0.0
                        || step > 9_007_199_254_740_991.0
                    {
                        return true;
                    }
                    let Some(transition) = build.get("transition") else {
                        return has_pending_build_delay(build);
                    };
                    let needs_native_composition = match native_transitions::resolve(transition) {
                        Ok(Some(spec)) => spec.duration_seconds > 0.0,
                        Ok(None) => false,
                        Err(_) => true,
                    };
                    needs_native_composition || has_pending_build_delay(build)
                }) || text_reveal_children_require_live_composition(layer)
            })
        })
}

fn text_reveal_children_require_live_composition(layer: &Value) -> bool {
    let Some(reveal_value) = layer.get("textReveal") else {
        return false;
    };
    if reveal_value.is_null() {
        return false;
    }
    let Some(reveal) = reveal_value.as_object() else {
        return true;
    };
    if !matches!(
        reveal.get("mode").and_then(Value::as_str),
        Some("paragraph" | "underline")
    ) {
        return true;
    }
    let Some(children_value) = reveal.get("children") else {
        return false;
    };
    let Some(children) = children_value.as_array() else {
        return true;
    };
    let inherited_transition = layer
        .get("build")
        .and_then(Value::as_object)
        .and_then(|build| build.get("transition"));
    let inherited_effect = match inherited_transition {
        Some(transition) => match native_transitions::resolve(transition) {
            Ok(Some(spec)) => spec.duration_seconds > 0.0,
            Ok(None) => false,
            Err(_) => true,
        },
        None => false,
    };
    children.iter().any(|child| {
        let Some(child) = child.as_object() else {
            return true;
        };
        if child.contains_key("transition") {
            return true;
        }
        if !child
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.trim().is_empty())
            || !child
                .get("index")
                .and_then(Value::as_u64)
                .is_some_and(|index| index <= 9_007_199_254_740_991)
            || child.get("start").is_some_and(|start| {
                !matches!(
                    start.as_str(),
                    Some("on-click" | "with-previous" | "after-previous" | "with-slide")
                )
            })
            || child.get("delaySeconds").is_some_and(|delay| {
                !delay
                    .as_f64()
                    .is_some_and(|delay| delay.is_finite() && delay >= 0.0)
            })
        {
            return true;
        }
        let Some(step) = child.get("step") else {
            return false;
        };
        if !step.as_f64().is_some_and(|step| {
            step.is_finite()
                && step >= 0.0
                && step.fract() == 0.0
                && step <= 9_007_199_254_740_991.0
        }) {
            return true;
        }
        inherited_effect || has_pending_build_delay(child)
    })
}

fn has_pending_build_delay(build: &Map<String, Value>) -> bool {
    build
        .get("delaySeconds")
        .and_then(Value::as_f64)
        .is_some_and(|delay| {
            delay.is_finite()
                && delay > 0.0
                && build.get("start").and_then(Value::as_str) != Some("after-previous")
        })
}

fn content_has_capture_fill(value: &Value) -> bool {
    match value {
        Value::Object(object) => {
            object.get("fillType").and_then(Value::as_str) == Some("capture-status-color")
                || object.values().any(content_has_capture_fill)
        }
        Value::Array(values) => values.iter().any(content_has_capture_fill),
        _ => false,
    }
}

fn content_has_scrolling_text(value: &Value, elapsed_seconds: f64) -> bool {
    match value {
        Value::Object(object) => {
            let scrolling = object.get("scrollingEnabled").and_then(Value::as_bool) == Some(true);
            let style = scrolling.then_some(object);
            style.is_some_and(|style| scrolling_is_active(style, elapsed_seconds))
                || object
                    .values()
                    .any(|value| content_has_scrolling_text(value, elapsed_seconds))
        }
        Value::Array(values) => values
            .iter()
            .any(|value| content_has_scrolling_text(value, elapsed_seconds)),
        _ => false,
    }
}

pub(crate) fn is_video_media_path(value: &str) -> bool {
    let path = value
        .split(['?', '#'])
        .next()
        .unwrap_or(value)
        .to_ascii_lowercase();
    [".mp4", ".mov", ".m4v", ".webm", ".mkv", ".avi"]
        .iter()
        .any(|extension| path.ends_with(extension))
}

const BACKGROUND_VIDEO_FIELDS: &[&str] = &[
    "backgroundMediaType",
    "backgroundMediaPath",
    "backgroundMediaUrl",
    "backgroundPlaybackState",
    "backgroundMediaHardwareDecoding",
    "backgroundScale",
    "backgroundMediaTransform",
    "backgroundEffects",
    "backgroundDesaturate",
    "backgroundBrightness",
    "backgroundContrast",
    "backgroundHue",
    "backgroundSaturation",
];

fn paint_background_media(
    output: &mut RenderTarget,
    content: &Value,
    renderer: &mut NativeRenderRuntime,
    background_image_cache: &mut VecDeque<CachedBackgroundImage>,
    outgoing_elapsed: Option<f64>,
    video_picture: Option<Arc<DynamicImage>>,
) {
    let Some((brightness, opacity)) = native_fill_playback::background_end_look(content) else {
        return paint_background_picture(
            output,
            content,
            renderer,
            background_image_cache,
            outgoing_elapsed,
            video_picture,
        );
    };
    let mut pixels = vec![0; output.pixels.len()];
    let mut target = RenderTarget {
        pixels: &mut pixels,
        width: output.width,
        height: output.height,
        dynamic_media: false,
        scroll_elapsed_seconds: output.scroll_elapsed_seconds,
    };
    paint_background_picture(
        &mut target,
        content,
        renderer,
        background_image_cache,
        outgoing_elapsed,
        video_picture,
    );
    output.dynamic_media |= target.dynamic_media;
    if brightness < 1. {
        native_fill_playback::darken(&mut pixels, brightness);
    }
    for (index, &pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        blend_pixel(
            output.pixels,
            output.width,
            index % output.width,
            index / output.width,
            pixel,
            opacity as f32,
        );
    }
}

fn paint_background_picture(
    output: &mut RenderTarget,
    content: &Value,
    renderer: &mut NativeRenderRuntime,
    background_image_cache: &mut VecDeque<CachedBackgroundImage>,
    outgoing_elapsed: Option<f64>,
    video_picture: Option<Arc<DynamicImage>>,
) {
    let media_type = content
        .get("backgroundMediaType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !media_type.eq_ignore_ascii_case("image") && !media_type.eq_ignore_ascii_case("video") {
        return;
    }
    let source = content
        .get("backgroundMediaPath")
        .or_else(|| content.get("backgroundMediaUrl"));
    let Some(path) = source.and_then(local_media_path) else {
        output.dynamic_media |= source
            .and_then(Value::as_str)
            .is_some_and(|source| !source.trim().is_empty());
        return;
    };
    // The output scene validated the chain; an invalid one leaves the CSS background.
    let Ok(effects) = content
        .get("backgroundEffects")
        .map_or(Ok(Vec::new()), crate::native_media_effects::resolve_chain)
    else {
        return;
    };
    let colors = ColorAdjustment::of_background(content);
    let changed = !effects.is_empty() || !colors.is_neutral();
    let applied = ImageEffects {
        effects: &effects,
        colors,
    };
    let (image, cacheable) = match content
        .get("backgroundMotionDesign")
        .filter(|_| !renderer.static_images)
    {
        Some(design) => {
            output.dynamic_media = true;
            if !crate::motion_background::live_shader_ready() {
                return;
            }
            if let Some(layer) = live_background_layer(
                content,
                design,
                (output.width, output.height),
                &renderer.output,
            ) {
                paint_live_layer(output, &layer);
            }
            return;
        }
        None if video_picture.is_some() => (video_picture, false),
        None => background_media_image(
            output,
            content,
            renderer,
            media_type,
            &path,
            outgoing_elapsed,
        ),
    };
    let Some(image) = image else {
        // The renderer is intentionally tolerant of media that is still
        // loading or has disappeared. Preserve the CSS background while the
        // next output update gives the path another chance. Stills decode
        // local images synchronously, so a failed image read or a missing file is
        // final there.
        output.dynamic_media |= !(renderer.static_images
            && (media_type.eq_ignore_ascii_case("image") || !path.exists()));
        return;
    };
    let animated = applied.animate();
    output.dynamic_media |= animated && !renderer.still;
    let cacheable = cacheable && !animated;
    let unchanged = ImageEffects {
        effects: &[],
        colors: ColorAdjustment::NEUTRAL,
    };
    let (image, applied) = if changed && !cacheable && outgoing_elapsed.is_none() {
        let background = Background {
            source: [source.unwrap_or(&Value::Null), &Value::Null],
            size: (image.width(), image.height()),
            // Each thread decodes its own video frames, while a photo is the same for all of them.
            picture: media_type.eq_ignore_ascii_case("video").then_some(&image),
            max_age: shared_background::MAX_AGE,
            effects: &effects,
            colors,
        };
        let compute = || changed_background_image(&image, applied).map(Arc::new);
        let Some(image) =
            shared_background::PICTURES.picture(background, &renderer.output, compute)
        else {
            return;
        };
        (image, unchanged)
    } else {
        (image, applied)
    };
    let scale = content
        .get("backgroundScale")
        .and_then(Value::as_str)
        .unwrap_or("fit");
    let picture_size = if content["backgroundMediaTransform"]["mediaCrop"] != true {
        None
    } else if media_type.eq_ignore_ascii_case("video") {
        crate::media_metadata::picture_size(&path).ok()
    } else {
        renderer
            .image_frame(&path)
            .ok()
            .map(|frame| (frame.image.width(), frame.image.height()))
    };
    paint_image_background(
        PixelSurface {
            pixels: output.pixels,
            width: output.width,
            height: output.height,
        },
        &image,
        ImagePlacement { scale, transform: content["backgroundMediaTransform"].as_object(), picture_size, filter: // This work happens synchronously on the output render path. Triangle
        // keeps a 1080p still responsive when it has to be scaled for a larger
        // physical output; Lanczos can visibly stall the transition.
        image::imageops::FilterType::Triangle },
        cacheable.then_some(background_image_cache),
        applied,
    );
}

/// Two outputs drift to at most half a frame apart. Sound must not reach one of them later than that.
fn live_picture_age(design: &Value) -> std::time::Duration {
    if design["studio"]["sensitivity"].as_f64() == Some(0.) {
        shared_background::MAX_AGE
    } else {
        std::time::Duration::from_millis(20)
    }
}

/// A live background as it covers an output of this size, trimmed like any other layer.
#[derive(Clone)]
pub(crate) struct LiveLayer {
    pixels: Arc<Vec<u8>>,
    bounds: Option<NativeLayerBounds>,
}

fn live_background_layer(
    content: &Value,
    design: &Value,
    (width, height): (usize, usize),
    output: &str,
) -> Option<LiveLayer> {
    // An invalid chain leaves the CSS background.
    let effects = content
        .get("backgroundEffects")
        .map_or(Ok(Vec::new()), crate::native_media_effects::resolve_chain)
        .ok()?;
    let applied = ImageEffects {
        effects: &effects,
        colors: ColorAdjustment::of_background(content),
    };
    let seconds = background_timer_seconds(content, design).ok()?;
    let placement = json!([
        content["backgroundSelectionId"],
        content["backgroundScale"],
        content["backgroundMediaTransform"],
    ]);
    let size = (width as u32, height as u32);
    let background = Background {
        source: [design, &placement],
        size,
        picture: None,
        max_age: live_picture_age(design),
        effects: applied.effects,
        colors: applied.colors,
    };
    shared_background::LAYERS.picture(background, output, || {
        let pixels = live_background_pixels(content, design, seconds, applied, size, output)?;
        let (pixels, bounds) = trim_canvas(pixels, width, height, false);
        Some(LiveLayer { pixels, bounds })
    })
}

fn live_background_pixels(
    content: &Value,
    design: &Value,
    seconds: Option<f32>,
    applied: ImageEffects<'_>,
    size: (u32, u32),
    output: &str,
) -> Option<Vec<u8>> {
    let selection = &content["backgroundSelectionId"];
    let scale = content["backgroundScale"].as_str().unwrap_or("fit");
    let target = (size.0 as usize, size.1 as usize);
    let mut pixels = vec![0; target.0 * target.1 * 4];
    let unmoved = background_unmoved(content);
    let live = |output| crate::motion_background::live_frame(design, seconds, selection, output);
    let mut applied = applied;
    let image = if unmoved {
        let live = live(Some((scale, size))).ok()?;
        if live.placed {
            let picture = &live.picture;
            copy_centered(
                &mut pixels,
                target,
                picture.as_bytes(),
                (picture.width() as usize, picture.height() as usize),
            );
            if !applied.colors.is_neutral() {
                applied.colors.apply(&mut pixels, 2);
            }
            return Some(pixels);
        }
        live.picture
    } else if applied.effects.is_empty() && applied.colors.is_neutral() {
        live(None).ok()?.picture
    } else {
        // Outputs of other sizes place the same picture differently.
        let background = Background {
            source: [design, selection],
            size: (0, 0),
            picture: None,
            max_age: live_picture_age(design),
            effects: applied.effects,
            colors: applied.colors,
        };
        let changed = shared_background::PICTURES.picture(background, output, || {
            changed_background_image(&live(None).ok()?.picture, applied).map(Arc::new)
        })?;
        applied = ImageEffects {
            effects: &[],
            colors: ColorAdjustment::NEUTRAL,
        };
        changed
    };
    paint_image_background(
        PixelSurface {
            pixels: &mut pixels,
            width: target.0,
            height: target.1,
        },
        &image,
        ImagePlacement {
            scale,
            transform: content["backgroundMediaTransform"].as_object(),
            picture_size: None,
            filter: image::imageops::FilterType::Triangle,
        },
        None,
        applied,
    );
    Some(pixels)
}

fn paint_live_layer(output: &mut RenderTarget, layer: &LiveLayer) {
    let Some(bounds) = layer.bounds else {
        return;
    };
    for (y, source) in layer.pixels.chunks_exact(bounds.width * 4).enumerate() {
        let start = ((bounds.y + y) * output.width + bounds.x) * 4;
        let row = &mut output.pixels[start..start + source.len()];
        for (x, color) in source.as_chunks::<4>().0.iter().enumerate() {
            blend_pixel(row, bounds.width, x, 0, *color, 1.0);
        }
    }
}

fn background_timer_seconds(content: &Value, design: &Value) -> Result<Option<f32>, String> {
    let timer = &design["studio"]["timer"];
    let Some(id) = timer["source"].as_str() else {
        return Ok(None);
    };
    let context = &content["linkedTextContext"];
    let source = context["countdownTimers"]
        .as_array()
        .and_then(|list| list.iter().find(|t| t["id"] == id))
        .ok_or("Missing linked background timer")?;
    let value = native_linked_text::timer_milliseconds(
        source,
        context["countdownTimerRuns"].get(id),
        chrono::Local::now(),
    ) as f32
        / 1000.0;
    Ok(Some(if timer["countUp"] == true {
        timer["seconds"].as_f64().ok_or("Invalid timer duration")? as f32 - value
    } else {
        value
    }))
}

fn background_unmoved(content: &Value) -> bool {
    content["backgroundMediaTransform"].is_null()
        && content
            .get("backgroundEffects")
            .is_none_or(|effects| effects.as_array().is_some_and(Vec::is_empty))
}

fn background_unadjusted(content: &Value) -> bool {
    background_unmoved(content) && ColorAdjustment::of_background(content).is_neutral()
}

/// Copies an opaque BGRA picture to the middle of the output and crops what falls outside.
fn copy_centered(
    pixels: &mut [u8],
    (width, height): (usize, usize),
    source: &[u8],
    (source_width, source_height): (usize, usize),
) {
    let (columns, rows) = (source_width.min(width), source_height.min(height));
    for y in 0..rows {
        let from =
            ((y + (source_height - rows) / 2) * source_width + (source_width - columns) / 2) * 4;
        let to = ((y + (height - rows) / 2) * width + (width - columns) / 2) * 4;
        pixels[to..to + columns * 4].copy_from_slice(&source[from..from + columns * 4]);
    }
}

fn background_media_image(
    output: &mut RenderTarget,
    content: &Value,
    renderer: &mut NativeRenderRuntime,
    media_type: &str,
    path: &Path,
    outgoing_elapsed: Option<f64>,
) -> (Option<Arc<DynamicImage>>, bool) {
    if media_type.eq_ignore_ascii_case("video") {
        return (
            background_video_frame(content, renderer, path, outgoing_elapsed),
            false,
        );
    }
    let unadjusted_fit = content["backgroundScale"].as_str().unwrap_or("fit") == "fit"
        && background_unadjusted(content);
    let frame = if unadjusted_fit {
        renderer.image_frame_for_size(path, output.width, output.height)
    } else if effects_animate(content.get("backgroundEffects")) {
        renderer.image_frame_for_effects(path, output.width.max(output.height) as u32)
    } else {
        renderer.image_frame(path)
    };
    match frame.ok() {
        Some(frame) => {
            output.dynamic_media |= frame.dynamic;
            (Some(frame.image), !frame.dynamic)
        }
        None => (None, false),
    }
}

fn local_media_path(value: &Value) -> Option<PathBuf> {
    resolve_media_path(value)
}

fn write_opaque_rgb(pixels: &mut [u8], rgb: &[u8]) {
    for (dest, &[red, green, blue]) in pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(rgb.as_chunks::<3>().0)
    {
        *dest = [blue, green, red, 255];
    }
}

/// The part of a scaled picture that lands in the target.
pub(crate) struct ScaledPart {
    pub scaled: (usize, usize),
    pub offset: (usize, usize),
    pub size: (usize, usize),
}

/// Paints a picture with the triangle filter over what is already in `pixels`.
fn paint_scaled<const CHANNELS: usize>(
    pixels: &mut [u8],
    stride: usize,
    source: &[u8],
    source_size: (usize, usize),
    part: ScaledPart,
) {
    resample::<CHANNELS>(
        pixels,
        stride,
        source,
        source_size,
        part,
        TRIANGLE,
        |row, x, color| {
            let alpha = color.get(3).copied().unwrap_or(255);
            let color = [color[2], color[1], color[0], alpha];
            blend_over(&mut row.as_chunks_mut::<4>().0[x], color, 1.);
        },
    );
}

/// How far a filter reaches in pixels, and the weight at a distance.
pub(crate) type Kernel = (f32, fn(f32) -> f32);

pub(crate) const TRIANGLE: Kernel = (1., |x| (1. - x.abs()).max(0.));
pub(crate) const LANCZOS: Kernel = (3., |x| {
    let sinc = |x: f32| {
        let x = x * std::f32::consts::PI;
        if x == 0. {
            1.
        } else {
            x.sin() / x
        }
    };
    if x.abs() < 3. {
        sinc(x) * sinc(x / 3.)
    } else {
        0.
    }
});

// The same separable filters as image::imageops::resize, on all threads. Each target row keeps only one
// row of floating-point samples instead of a full intermediate frame, and what falls outside the target
// is skipped.
fn resample<const CHANNELS: usize>(
    pixels: &mut [u8],
    stride: usize,
    source: &[u8],
    (source_width, source_height): (usize, usize),
    part: ScaledPart,
    (reach, kernel): Kernel,
    store: impl Fn(&mut [u8], usize, [u8; CHANNELS]) + Sync,
) {
    let taps = |source: usize, target: usize, index: usize, weights: &mut Vec<f32>| {
        let ratio = source as f32 / target as f32;
        let spread = ratio.max(1.);
        let center = (index as f32 + 0.5) * ratio;
        let first = (center - reach * spread).floor() as usize;
        let end = source.min((center + reach * spread).ceil() as usize);
        weights.clear();
        weights.extend((first..end).map(|pos| kernel((pos as f32 - (center - 0.5)) / spread)));
        let sum: f32 = weights.iter().sum();
        for weight in weights {
            *weight /= sum;
        }
        first
    };

    let (width, height) = part.size;
    let horizontal: Vec<_> = (0..width)
        .map(|x| {
            let mut weights = Vec::new();
            let first = taps(source_width, part.scaled.0, x + part.offset.0, &mut weights);
            (first, weights)
        })
        .collect();
    let (Some((left, _)), Some((last, weights))) = (horizontal.first(), horizontal.last()) else {
        return;
    };
    let (left, right) = (*left, last + weights.len());
    let end = pixels.len().min(height * stride);
    for_each_row(&mut pixels[..end], stride, |y, dest| {
        let mut vertical = Vec::new();
        let mut row = vec![[0f32; CHANNELS]; right - left];
        let first = taps(
            source_height,
            part.scaled.1,
            y + part.offset.1,
            &mut vertical,
        );
        for (dy, &weight) in vertical.iter().enumerate() {
            let start = (first + dy) * source_width;
            let source = &source.as_chunks::<CHANNELS>().0[start + left..start + right];
            for (values, bytes) in row.as_flattened_mut().iter_mut().zip(source.as_flattened()) {
                *values += f32::from(*bytes) * weight;
            }
        }
        for (x, (first, weights)) in horizontal.iter().enumerate() {
            let mut color = [0f32; CHANNELS];
            for (sample, &weight) in row[first - left..].iter().zip(weights) {
                for channel in 0..CHANNELS {
                    color[channel] += sample[channel] * weight;
                }
            }
            // The conversion clamps, so adding a half is the same as `round`, without its call.
            store(dest, x, color.map(|value| (value + 0.5) as u8));
        }
    });
}

/// The asset as its settings show it, in the shape of the picture and within 480 by 270.
/// `picture_size` is the size of the source, in whose pixels a crop counts.
pub(crate) fn asset_thumbnail(
    image: DynamicImage,
    picture_size: (u32, u32),
    asset: &Value,
) -> Result<NativeFrame, String> {
    let effects = asset
        .get("mediaEffects")
        .map_or(Ok(Vec::new()), crate::native_media_effects::resolve_chain)?;
    let (width, height) = (480, 270);
    let picture = (image.width(), image.height());
    let mut pixels = vec![0; width * height * 4];
    let transform = crate::output_scene::media_transform(asset);
    paint_image_background(
        PixelSurface {
            pixels: &mut pixels,
            width,
            height,
        },
        &Arc::new(image),
        ImagePlacement {
            scale: crate::output_scene::asset_scale(asset).unwrap_or("fit"),
            transform: transform.as_ref().and_then(Value::as_object),
            picture_size: Some(picture_size),
            filter: image::imageops::FilterType::Triangle,
        },
        None,
        ImageEffects {
            effects: &effects,
            colors: ColorAdjustment {
                desaturate: asset["mediaDesaturate"] == true,
                brightness: asset["mediaBrightness"].as_f64().unwrap_or(0.0),
                contrast: asset["mediaContrast"].as_f64().unwrap_or(1.0),
                hue: asset["mediaHue"].as_f64().unwrap_or(0.0),
                saturation: asset["mediaSaturation"].as_f64().unwrap_or(1.0),
            },
        },
    );
    NativeFrame {
        width,
        height,
        pixels,
        dynamic_media: false,
    }
    .trim_to_picture(asset, || Ok(picture))
}

fn paint_image_background(
    PixelSurface {
        pixels,
        width,
        height,
    }: PixelSurface<'_>,
    image: &Arc<DynamicImage>,
    ImagePlacement {
        scale,
        transform,
        picture_size,
        filter,
    }: ImagePlacement<'_>,
    cache: Option<&mut VecDeque<CachedBackgroundImage>>,
    ImageEffects { effects, colors }: ImageEffects<'_>,
) {
    // FFmpeg supplies opaque RGB. Write directly into the output plane when no
    // resampling or effects are needed, avoiding a full RGBA allocation and scan.
    if cache.is_none()
        && transform.is_none()
        && image.width() as usize == width
        && image.height() as usize == height
        && effects.is_empty()
        && colors.is_neutral()
    {
        if let Some(rgb) = image.as_rgb8() {
            write_opaque_rgb(pixels, rgb.as_raw());
            return;
        }
    }
    let normalized_scale = scale.to_ascii_lowercase();
    if let Some(cache) = cache {
        let cache_index = cache.iter().position(|cached| {
            Arc::ptr_eq(&cached.source_image, image)
                && cached.width == width
                && cached.height == height
                && cached.transform.as_ref() == transform
                && cached.scale == normalized_scale
                && cached.effects == effects
                && cached.colors == colors
        });
        if let Some(index) = cache_index {
            let cached = cache.remove(index).expect("cached background exists");
            paint_background_layers(pixels, width, height, &cached.layers);
            cache.push_back(cached);
            return;
        }
        let cached = CachedBackgroundImage {
            transform: transform.cloned(),
            effects: effects.to_vec(),
            colors,
            source_image: Arc::clone(image),
            width,
            height,
            scale: normalized_scale,
            layers: render_background_layers(
                (width, height),
                image.as_ref(),
                ImagePlacement {
                    scale,
                    transform,
                    picture_size,
                    filter,
                },
                ImageEffects { effects, colors },
            ),
        };
        paint_background_layers(pixels, width, height, &cached.layers);
        let bytes = cached.bytes();
        const CACHE_BYTES: usize = 64 * 1024 * 1024;
        if bytes <= CACHE_BYTES {
            while cache.len() >= 8
                || cache
                    .iter()
                    .map(CachedBackgroundImage::bytes)
                    .sum::<usize>()
                    + bytes
                    > CACHE_BYTES
            {
                cache.pop_front();
            }
            cache.push_back(cached);
        }
        return;
    }

    let placement = ImagePlacement {
        scale,
        transform,
        picture_size,
        filter,
    };
    let effects = ImageEffects { effects, colors };
    if transform.is_none() && scale.eq_ignore_ascii_case("blur") {
        let layers = render_background_layers((width, height), image, placement, effects);
        paint_background_layers(pixels, width, height, &layers);
        return;
    }
    // A moving picture changes every frame, so it goes straight into the output.
    let changed = changed_background_image(image, effects);
    let surface = PixelSurface {
        pixels,
        width,
        height,
    };
    paint_placed_background(surface, changed.as_ref().unwrap_or(image), placement);
}

/// The background with its color adjustments and effects, or `None` without any.
fn changed_background_image(
    image: &DynamicImage,
    ImageEffects { effects, colors }: ImageEffects<'_>,
) -> Option<DynamicImage> {
    let adjusted = adjusted_media_image(image, colors);
    if effects.is_empty() {
        return adjusted;
    }
    // Effects run on the source resolution, after the color adjustments.
    Some(DynamicImage::ImageRgba8(
        crate::native_media_effects::apply_chain(
            &borrowed_rgba(adjusted.as_ref().unwrap_or(image)),
            effects,
            native_output_elapsed_seconds(),
        ),
    ))
}

fn paint_placed_background(
    surface: PixelSurface<'_>,
    image: &DynamicImage,
    ImagePlacement {
        scale,
        transform,
        picture_size,
        filter,
    }: ImagePlacement<'_>,
) {
    let unmoved = serde_json::Map::new();
    let transform = transform.unwrap_or(&unmoved);
    let (target_width, target_height) = (surface.width, surface.height);
    paint_image_in_rect(
        surface,
        image,
        ImageRect {
            left: 0,
            top: 0,
            target_width,
            target_height,
        },
        ImageStyle {
            scale,
            alignment: transform
                .get("mediaAlignment")
                .and_then(Value::as_str)
                .unwrap_or("Middle Center"),
            opacity: 1.,
            layer: transform,
            shape: None,
            crop_scale_x: 1.,
            crop_scale_y: 1.,
            picture_size: Some(picture_size.unwrap_or((image.width(), image.height()))),
            feather_amount: ShapeFeather::NONE,
            filter,
        },
    );
}

fn media_hue_matrix(degrees: f64) -> [[f64; 3]; 3] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [
        [
            0.213 + cos * 0.787 - sin * 0.213,
            0.715 - cos * 0.715 - sin * 0.715,
            0.072 - cos * 0.072 + sin * 0.928,
        ],
        [
            0.213 - cos * 0.213 + sin * 0.143,
            0.715 + cos * 0.285 + sin * 0.140,
            0.072 - cos * 0.072 - sin * 0.283,
        ],
        [
            0.213 - cos * 0.213 - sin * 0.787,
            0.715 - cos * 0.715 + sin * 0.715,
            0.072 + cos * 0.928 + sin * 0.072,
        ],
    ]
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ColorAdjustment {
    desaturate: bool,
    brightness: f64,
    contrast: f64,
    hue: f64,
    saturation: f64,
}

impl ColorAdjustment {
    const NEUTRAL: Self = Self {
        desaturate: false,
        brightness: 0.,
        contrast: 1.,
        hue: 0.,
        saturation: 1.,
    };

    fn of_background(content: &Value) -> Self {
        let number = |key: &str, neutral| content[key].as_f64().unwrap_or(neutral);
        Self {
            desaturate: content["backgroundDesaturate"] == true,
            brightness: number("backgroundBrightness", 0.),
            contrast: number("backgroundContrast", 1.),
            hue: number("backgroundHue", 0.),
            saturation: number("backgroundSaturation", 1.),
        }
    }

    fn is_neutral(&self) -> bool {
        *self == Self::NEUTRAL
    }

    /// `red` is the index of the red channel: 0 for RGBA and 2 for BGRA.
    fn apply(&self, pixels: &mut [u8], red: usize) {
        let blue = 2 - red;
        let hue_matrix = media_hue_matrix(self.hue);
        let levels: [u8; 256] = std::array::from_fn(|level| {
            let bright = (level as f64 + self.brightness * 255.0).clamp(0.0, 255.0);
            ((bright - 127.5) * self.contrast + 127.5)
                .round()
                .clamp(0.0, 255.0) as u8
        });
        let recolor = |pixel: &mut [u8; 4]| {
            if self.desaturate {
                let [r, g, b] = [red, 1, blue].map(|channel| u32::from(pixel[channel]));
                let gray = ((2126 * r + 7152 * g + 722 * b) / 10_000) as u8;
                pixel[..3].fill(gray);
            }
            if self.hue != 0.0 || self.saturation != 1.0 {
                let source = [red, 1, blue].map(|channel| f64::from(pixel[channel]));
                let rotated = hue_matrix.map(|row| {
                    (row[0] * source[0] + row[1] * source[1] + row[2] * source[2]).clamp(0.0, 255.0)
                });
                let luminance = rotated[0] * 0.213 + rotated[1] * 0.715 + rotated[2] * 0.072;
                for (channel, value) in [red, 1, blue].into_iter().zip(rotated) {
                    // The conversion clamps, so adding a half is the same as `round`, without its call.
                    pixel[channel] =
                        (luminance + self.saturation * (value - luminance) + 0.5) as u8;
                }
            }
            for channel in &mut pixel[..3] {
                *channel = levels[usize::from(*channel)];
            }
        };
        for_each_row(pixels.as_chunks_mut::<4>().0, 1024, |_, part| {
            part.iter_mut().for_each(recolor);
        });
    }
}

fn adjusted_media_image(image: &DynamicImage, colors: ColorAdjustment) -> Option<DynamicImage> {
    (!colors.is_neutral()).then(|| {
        let mut pixels = rgba_copy(image);
        colors.apply(&mut pixels, 0);
        DynamicImage::ImageRgba8(pixels)
    })
}

/// Applies an object's color adjustments and effect chain (`{prefix}Effects`), once for all outputs.
/// Returns the image and whether the chain animates; `None` when the chain is
/// invalid (content is validated with the workspace, so this is not expected).
fn adjusted_object_media_image(
    image: &Arc<DynamicImage>,
    fields: &serde_json::Map<String, Value>,
    prefix: &str,
    renderer: &NativeRenderRuntime,
    photo: Option<&Path>,
) -> Option<(Arc<DynamicImage>, bool)> {
    let number = |suffix: &str, neutral: f64| {
        json_number(fields.get(&format!("{prefix}{suffix}"))).unwrap_or(neutral)
    };
    let effects = match fields.get(&format!("{prefix}Effects")) {
        Some(chain) => crate::native_media_effects::resolve_chain(chain).ok()?,
        None => Vec::new(),
    };
    let colors = ColorAdjustment {
        desaturate: false,
        brightness: number("Brightness", 0.0),
        contrast: number("Contrast", 1.0),
        hue: number("Hue", 0.0),
        saturation: number("Saturation", 1.0),
    };
    if effects.is_empty() && colors.is_neutral() {
        return Some((image.clone(), false));
    }
    let applied = ImageEffects {
        effects: &effects,
        colors,
    };
    let compute = || changed_background_image(image, applied).map(Arc::new);
    let changed = if renderer.static_images {
        compute()
    } else {
        let photo_path = json!(photo);
        let background = Background {
            source: [&photo_path, &Value::Null],
            size: (image.width(), image.height()),
            picture: photo.is_none().then_some(image),
            max_age: shared_background::MAX_AGE,
            effects: &effects,
            colors,
        };
        shared_background::PICTURES.picture(background, &renderer.output, compute)
    };
    Some((changed?, applied.animate()))
}

fn render_background_layers(
    (width, height): (usize, usize),
    image: &DynamicImage,
    placement: ImagePlacement<'_>,
    effects: ImageEffects<'_>,
) -> Vec<RenderedBackgroundLayer> {
    let changed = changed_background_image(image, effects);
    let image = changed.as_ref().unwrap_or(image);
    let ImagePlacement {
        scale,
        transform,
        filter,
        ..
    } = placement;
    if transform.is_some() {
        let mut pixels = vec![0; width * height * 4];
        let surface = PixelSurface {
            pixels: &mut pixels,
            width,
            height,
        };
        paint_placed_background(surface, image, placement);
        return vec![RenderedBackgroundLayer {
            pixels,
            width,
            height,
            opaque: false,
            left: 0,
            top: 0,
        }];
    }
    let width_u32 = width as u32;
    let height_u32 = height as u32;
    if scale.eq_ignore_ascii_case("blur") {
        let fitted = image.resize(width_u32, height_u32, filter).to_rgba8();
        let left = width.saturating_sub(fitted.width() as usize) / 2;
        let top = height.saturating_sub(fitted.height() as usize) / 2;
        let fitted = rendered_background_layer(fitted, left as isize, top as isize);
        if fitted.opaque && (fitted.width, fitted.height) == (width, height) {
            return vec![fitted];
        }
        let blurred = scale_blur_backdrop(image, width_u32, height_u32);
        return vec![rendered_background_layer(blurred, 0, 0), fitted];
    }

    let rendered = if image.width() == width_u32 && image.height() == height_u32 {
        match changed {
            Some(image) => image.into_rgba8(),
            None => image.to_rgba8(),
        }
    } else if scale.eq_ignore_ascii_case("stretch") {
        image.resize_exact(width_u32, height_u32, filter).to_rgba8()
    } else if scale.eq_ignore_ascii_case("fill") {
        // Scaling first would also scale everything that falls outside the output.
        let cropped = crop_to_shape(image, width_u32, height_u32).into_rgba8();
        scale_picture(&cropped, width_u32, height_u32, filter)
    } else {
        let (source_width, source_height) = (f64::from(image.width()), f64::from(image.height()));
        let factor = (width as f64 / source_width).min(height as f64 / source_height);
        let fitted_width = fitted_side(source_width * factor, width) as u32;
        let fitted_height = fitted_side(source_height * factor, height) as u32;
        if image.width() >= width_u32 && image.height() >= height_u32 {
            image.thumbnail_exact(fitted_width, fitted_height)
        } else {
            image.resize_exact(fitted_width, fitted_height, filter)
        }
        .to_rgba8()
    };
    let left = width.saturating_sub(rendered.width() as usize) / 2;
    let top = height.saturating_sub(rendered.height() as usize) / 2;
    vec![rendered_background_layer(
        rendered,
        left as isize,
        top as isize,
    )]
}

pub(crate) fn borrowed_rgba(image: &DynamicImage) -> std::borrow::Cow<'_, image::RgbaImage> {
    match image.as_rgba8() {
        Some(image) => std::borrow::Cow::Borrowed(image),
        None => std::borrow::Cow::Owned(rgba_copy(image)),
    }
}

/// `to_rgba8` on all threads, because video pictures need it for every frame.
fn rgba_copy(image: &DynamicImage) -> image::RgbaImage {
    let source: &[u8] = match image {
        DynamicImage::ImageRgb8(rgb) => rgb,
        _ => return image.to_rgba8(),
    };
    let width = image.width() as usize;
    let mut copy = image::RgbaImage::new(image.width(), image.height());
    for_each_row(&mut copy, width * 4, |y, row| {
        let source = &source[y * width * 3..][..width * 3];
        for (pixel, &[red, green, blue]) in row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(source.as_chunks::<3>().0)
        {
            *pixel = [red, green, blue, 255];
        }
    });
    copy
}

/// The largest centered part of the image with the shape of `width` by `height`.
fn crop_to_shape(image: &DynamicImage, width: u32, height: u32) -> DynamicImage {
    let (source_width, source_height) = (f64::from(image.width()), f64::from(image.height()));
    let factor = (source_width / f64::from(width)).min(source_height / f64::from(height));
    let crop_width = ((f64::from(width) * factor).round() as u32).clamp(1, image.width());
    let crop_height = ((f64::from(height) * factor).round() as u32).clamp(1, image.height());
    image.crop_imm(
        (image.width() - crop_width) / 2,
        (image.height() - crop_height) / 2,
        crop_width,
        crop_height,
    )
}

/// The image filling `width` by `height`, blurred at an eighth of that size because the blur hides the detail.
fn scale_blur_backdrop(image: &DynamicImage, width: u32, height: u32) -> image::RgbaImage {
    // A layer collapsed to zero on one side still reaches this point.
    let (width, height) = (width.max(1), height.max(1));
    let cropped = crop_to_shape(image, width, height).into_rgba8();
    let small = scale_picture(
        &cropped,
        width.div_ceil(8),
        height.div_ceil(8),
        image::imageops::FilterType::Triangle,
    );
    let blurred = DynamicImage::ImageRgba8(small).blur(2.75).into_rgba8();
    scale_picture(
        &blurred,
        width,
        height,
        image::imageops::FilterType::Triangle,
    )
}

/// `image::imageops::resize` on all threads, for the two filters of the output render path.
fn scale_picture(
    image: &image::RgbaImage,
    width: u32,
    height: u32,
    filter: image::imageops::FilterType,
) -> image::RgbaImage {
    let kernel = match filter {
        _ if image.dimensions() == (width, height) => return image.clone(),
        image::imageops::FilterType::Triangle => TRIANGLE,
        image::imageops::FilterType::Lanczos3 => LANCZOS,
        _ => return image::imageops::resize(image, width, height, filter),
    };
    let size = (width as usize, height as usize);
    let part = ScaledPart {
        scaled: size,
        offset: (0, 0),
        size,
    };
    scale_part(image, part, kernel)
}

pub(crate) fn scale_part(
    image: &image::RgbaImage,
    part: ScaledPart,
    kernel: Kernel,
) -> image::RgbaImage {
    let mut scaled = image::RgbaImage::new(part.size.0 as u32, part.size.1 as u32);
    resample::<4>(
        &mut scaled,
        part.size.0 * 4,
        image,
        (image.width() as usize, image.height() as usize),
        part,
        kernel,
        |row, x, color| row[x * 4..][..4].copy_from_slice(&color),
    );
    scaled
}

fn rendered_background_layer(
    image: image::RgbaImage,
    left: isize,
    top: isize,
) -> RenderedBackgroundLayer {
    let width = image.width() as usize;
    let height = image.height() as usize;
    let transparent = std::sync::atomic::AtomicBool::new(false);
    let mut pixels = image.into_raw();
    for_each_row(&mut pixels, width * 4, |_, row| {
        let mut alpha = 255;
        for pixel in row.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            alpha &= pixel[3];
        }
        if alpha != 255 {
            transparent.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    RenderedBackgroundLayer {
        pixels,
        width,
        height,
        opaque: !transparent.into_inner(),
        left,
        top,
    }
}

fn paint_background_layers(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    layers: &[RenderedBackgroundLayer],
) {
    for layer in layers {
        draw_background_layer(pixels, width, height, layer);
    }
}

fn draw_background_layer(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    layer: &RenderedBackgroundLayer,
) {
    let source_left = (-layer.left).max(0) as usize;
    let source_right = layer
        .width
        .min((width as isize - layer.left).max(0) as usize);
    if source_left >= source_right {
        return;
    }
    let first = layer.top.clamp(0, height as isize) as usize;
    let last = (layer.top + layer.height as isize).clamp(first as isize, height as isize) as usize;
    for_each_row(
        &mut pixels[first * width * 4..last * width * 4],
        width * 4,
        |row, pixels| {
            let source_y = ((first + row) as isize - layer.top) as usize;
            let source_start = (source_y * layer.width + source_left) * 4;
            let source_end = (source_y * layer.width + source_right) * 4;
            let target_x = layer.left + source_left as isize;
            let target_start = target_x as usize * 4;
            let target_end = target_start + source_end - source_start;
            if layer.opaque {
                pixels[target_start..target_end]
                    .copy_from_slice(&layer.pixels[source_start..source_end]);
                return;
            }
            for (offset, source) in layer.pixels[source_start..source_end]
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
            {
                blend_pixel(
                    pixels,
                    width,
                    target_x as usize + offset,
                    0,
                    [source[0], source[1], source[2], source[3]],
                    1.0,
                );
            }
        },
    );
}

fn background_css(value: &Value) -> Option<String> {
    match value {
        Value::String(value) if !value.trim().is_empty() => Some(value.clone()),
        Value::Object(value) => value
            .get("css")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                value
                    .get("color")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }),
        _ => None,
    }
}

/// An opaque matte to display while the canvas bitmap is being rendered.
pub fn opaque_canvas_matte(slide: &Value, kind: CanvasRenderKind) -> Option<u32> {
    if slide["backgroundEnabled"] == false || matches!(kind, CanvasRenderKind::Mask) {
        return None;
    }
    let css = match background_css(&slide["background"]) {
        Some(css) => css,
        None if matches!(kind, CanvasRenderKind::Stage) => return Some(0),
        None => return None,
    };
    let [blue, green, red, alpha] = if let Some((stops, _)) = parse_linear_gradient(&css) {
        if stops.iter().any(|(_, color)| color[3] != 255) {
            return None;
        }
        stops.first()?.1
    } else {
        // Keep the same default as paint_css_background for unsupported CSS.
        parse_color(&css).unwrap_or([0, 0, 0, 255])
    };
    (alpha == 255).then_some(u32::from_be_bytes([0, red, green, blue]))
}

fn suppresses_text_fallback(slide: &SceneSlide) -> bool {
    slide.source.contains_key("primaryTextLayerId")
        || slide
            .source
            .get("layers")
            .and_then(Value::as_array)
            .is_some_and(|layers| {
                layers.iter().filter_map(Value::as_object).any(|layer| {
                    crate::scene::is_text_layer(layer)
                        && ["build", "buildOut", "textReveal"]
                            .iter()
                            .any(|key| layer.get(*key).is_some_and(Value::is_object))
                })
            })
}

fn draw_scene_slide(
    output: &mut RenderTarget,
    slide: &SceneSlide,
    fallback: &str,
    linked_text_context: &Value,
    use_presentation_text: bool,
    renderer: &mut NativeRenderRuntime,
) -> bool {
    if native_object_links::validate(&slide.source).is_err() {
        return false;
    }
    let mut rendered_text = false;
    for layer in &slide.layers {
        rendered_text |= draw_scene_layer(
            output,
            slide,
            layer,
            fallback,
            linked_text_context,
            use_presentation_text,
            true,
            renderer,
            None,
        );
    }
    rendered_text
}

#[path = "native_compositor/object_transform.rs"]
mod object_transform;

#[allow(clippy::too_many_arguments)]
fn draw_scene_layer(
    output: &mut RenderTarget,
    slide: &SceneSlide,
    layer: &SceneLayer,
    fallback: &str,
    linked_text_context: &Value,
    use_presentation_text: bool,
    paint_box: bool,
    renderer: &mut NativeRenderRuntime,
    text_reveal_visual: Option<&native_object_builds::TextRevealVisual>,
) -> bool {
    if let Some(link) = layer.source.get("visibilityLink") {
        output.dynamic_media |= !renderer.still;
        let element_text = |id: &str| {
            let target = slide
                .source
                .get("layers")?
                .as_array()?
                .iter()
                .find(|candidate| candidate.get("id").and_then(Value::as_str) == Some(id))?
                .as_object()?;
            let base = target.get("text").and_then(Value::as_str).unwrap_or("");
            Some(resolve_linked_text(
                base,
                &merged_text_style(&slide.source, target),
                linked_text_context,
            ))
        };
        if !native_linked_text::visibility_link_visible(link, linked_text_context, &element_text) {
            return layer.text_layer;
        }
    }
    if (layer.source.get("fillType").and_then(Value::as_str) == Some("slide-object")
        || merged_text_style(&slide.source, &layer.source)
            .get("linkedTextSource")
            .and_then(Value::as_str)
            == Some("Object"))
        && native_object_links::validate(&slide.source).is_err()
    {
        return false;
    }
    let Ok(resolved) = native_object_links::resolve(
        slide,
        &layer.source,
        linked_text_context,
        fallback,
        use_presentation_text,
    ) else {
        return false;
    };
    let mut resolved_layer = layer.clone();
    resolved_layer.source = resolved;
    let stage_style = merged_text_style(&slide.source, &resolved_layer.source);
    if stage_style.get("linkedTextSource").and_then(Value::as_str) == Some("Stage Message")
        && stage_style
            .get("linkedTextEnabled")
            .and_then(Value::as_bool)
            != Some(false)
        && stage_style
            .get("linkedTextStageMessageFlash")
            .and_then(Value::as_bool)
            == Some(true)
        && !resolve_linked_text("", &stage_style, linked_text_context).is_empty()
        && chrono::Utc::now().timestamp_millis().rem_euclid(1000) < 500
    {
        if let Some(color) = stage_style
            .get("linkedTextStageMessageFlashColor")
            .and_then(Value::as_str)
        {
            resolved_layer.source.insert("fill".into(), json!(color));
            resolved_layer
                .source
                .insert("fillType".into(), json!("color"));
            resolved_layer
                .source
                .insert("fillEnabled".into(), json!(true));
        }
    }
    resolved_layer.text_layer |= matches!(
        stage_style.get("linkedTextSource").and_then(Value::as_str),
        Some("Object" | "Countdown Timer" | "Video Countdown" | "System Clock")
    ) && stage_style
        .get("linkedTextEnabled")
        .and_then(Value::as_bool)
        != Some(false);
    let layer = &resolved_layer;
    let map_carets = renderer.captures_canvas_text(&layer.source);
    let mut draw = |target: &mut RenderTarget<'_>, slide: &SceneSlide, layer: &SceneLayer| {
        draw_scene_layer_content(
            target,
            slide,
            layer,
            fallback,
            linked_text_context,
            use_presentation_text,
            paint_box,
            renderer,
            text_reveal_visual,
        )
    };
    let before = object_transform::save_beside_picture(output, slide);
    let rendered = if let Some(transform) = object_transform::Transform::new(output, slide, layer) {
        let rendered = transform.draw(output, slide, layer, draw);
        if map_carets {
            transform.map_text_layout(
                output.width,
                output.height,
                &mut renderer.canvas_text_layout,
            );
        }
        rendered
    } else {
        draw(output, slide, layer)
    };
    if let Some(before) = before {
        object_transform::restore_beside_picture(output, slide, &before);
    }
    rendered
}

#[allow(clippy::too_many_arguments)]
fn draw_scene_layer_content(
    output: &mut RenderTarget,
    slide: &SceneSlide,
    layer: &SceneLayer,
    fallback: &str,
    linked_text_context: &Value,
    use_presentation_text: bool,
    paint_box: bool,
    renderer: &mut NativeRenderRuntime,
    text_reveal_visual: Option<&native_object_builds::TextRevealVisual>,
) -> bool {
    if layer.source.get("fillType").and_then(Value::as_str) == Some("chord-chart") {
        if paint_box {
            native_chart::draw(output, slide, layer, linked_text_context, renderer);
        }
        let mut outline = layer.clone();
        outline.source.insert("fillType".into(), json!("none"));
        return layer.text_layer
            && draw_text_layer(
                output,
                slide,
                &outline,
                TextLayerOptions {
                    fallback,
                    linked_text_context,
                    use_presentation_text,
                    paint_box,
                },
                renderer,
                text_reveal_visual,
            );
    }
    if native_stage_previews::is_preview(&layer.source) {
        let mut outline = layer.clone();
        outline.source.insert("fillType".into(), json!("none"));
        if paint_box {
            draw_shape_layer(output, slide, &outline, renderer);
            native_stage_previews::draw(output, slide, layer, linked_text_context, renderer);
        }
        return layer.text_layer
            && draw_text_layer(
                output,
                slide,
                &outline,
                TextLayerOptions {
                    fallback,
                    linked_text_context,
                    use_presentation_text,
                    paint_box,
                },
                renderer,
                text_reveal_visual,
            );
    }
    match layer.kind {
        SceneLayerKind::Shape => {
            let line_mask = layer.text_layer
                && merged_text_style(&slide.source, &layer.source)
                    .get("linesOnlyEnabled")
                    .and_then(Value::as_bool)
                    == Some(true);
            if paint_box && !line_mask {
                draw_shape_layer(output, slide, layer, renderer);
            }
            (layer.text_layer || renderer.captures_canvas_text(&layer.source))
                && draw_text_layer(
                    output,
                    slide,
                    layer,
                    TextLayerOptions {
                        fallback,
                        linked_text_context,
                        use_presentation_text,
                        paint_box: paint_box && line_mask,
                    },
                    renderer,
                    text_reveal_visual,
                )
        }
        SceneLayerKind::Text => draw_text_layer(
            output,
            slide,
            layer,
            TextLayerOptions {
                fallback,
                linked_text_context,
                use_presentation_text,
                paint_box,
            },
            renderer,
            text_reveal_visual,
        ),
        SceneLayerKind::Media => {
            if paint_box {
                let _ =
                    draw_slide_media(output, &layer.source, slide.width, slide.height, renderer);
            }
            false
        }
        SceneLayerKind::Other => false,
    }
}

fn draw_shape_layer(
    output: &mut RenderTarget,
    slide: &SceneSlide,
    layer: &SceneLayer,
    renderer: &mut NativeRenderRuntime,
) -> bool {
    let source = &layer.source;
    let bounds = source.get("bounds").and_then(Value::as_object);
    let x = bounds
        .and_then(|value| json_number(value.get("x")))
        .unwrap_or(0.0);
    let y = bounds
        .and_then(|value| json_number(value.get("y")))
        .unwrap_or(0.0);
    let width = bounds
        .and_then(|value| json_number(value.get("width")))
        .unwrap_or(slide.width);
    let height = bounds
        .and_then(|value| json_number(value.get("height")))
        .unwrap_or(slide.height);
    if width <= 0.0 || height <= 0.0 {
        return false;
    }
    let left = (x / slide.width * output.width as f64).round() as isize;
    let top = (y / slide.height * output.height as f64).round() as isize;
    let right = ((x + width) / slide.width * output.width as f64).round() as isize;
    let bottom = ((y + height) / slide.height * output.height as f64).round() as isize;
    let geometry = ShapeGeometry::from_layer(source, x, y, width, height);
    let feather_amount = shape_feather_amount(source);
    let fill = shape_fill_css(source);
    let opacity =
        (json_number(source.get("opacity")).unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) as f32;
    let mut rendered = false;
    if draw_shape_shadow(
        output,
        source,
        left,
        top,
        right,
        bottom,
        slide.height,
        opacity,
        &geometry,
        feather_amount,
        None,
    ) {
        rendered = true;
    }
    if geometry.is_closed()
        && paint_shape_background_effect(
            output,
            source,
            left,
            top,
            right,
            bottom,
            opacity,
            &geometry,
            feather_amount,
            output.height as f64 / slide.height,
        )
    {
        rendered = true;
    }
    if fill != "transparent" && geometry.is_closed() {
        paint_shape_css(
            PixelSurface {
                pixels: output.pixels,
                width: output.width,
                height: output.height,
            },
            ShapeBounds {
                left,
                top,
                right,
                bottom,
            },
            ShapeFill {
                css: &fill,
                opacity,
                geometry: &geometry,
                feather_amount,
            },
        );
        rendered = true;
    }

    // A shape can use an image/video as its fill. Preserve the shape fill
    // as the fallback while replacing only the media-capable part with a
    // decoded local raster image, matching the browser renderer's
    // prepend/media-fill layer order.
    if source
        .get("fillType")
        .and_then(Value::as_str)
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("media")
                || value.eq_ignore_ascii_case("ndi")
                || value.eq_ignore_ascii_case("web")
        })
        && draw_slide_media_in_bounds(
            output,
            source,
            left,
            top,
            right,
            bottom,
            renderer,
            Some(&geometry),
            (width, height),
            output.width as f64 / slide.width,
            output.height as f64 / slide.height,
            feather_amount,
        )
    {
        rendered = true;
    }

    if let Some(edges) = flat_line_edges(source, &geometry, [x, y, width, height]) {
        let scale_x = output.width as f64 / slide.width;
        let scale_y = output.height as f64 / slide.height;
        let left = (edges[0] * scale_x).round() as isize;
        let top = (edges[1] * scale_y).round() as isize;
        paint_shape_css(
            PixelSurface {
                pixels: output.pixels,
                width: output.width,
                height: output.height,
            },
            ShapeBounds {
                left,
                top,
                right: ((edges[2] * scale_x).round() as isize).max(left + 1),
                bottom: ((edges[3] * scale_y).round() as isize).max(top + 1),
            },
            ShapeFill {
                css: stroke_color(source),
                opacity,
                geometry: &ShapeGeometry::Rectangle,
                feather_amount,
            },
        );
        rendered = true;
    } else if draw_layer_border(
        output,
        source,
        left,
        top,
        right,
        bottom,
        output.height as f64 / slide.height,
        opacity,
        &geometry,
        feather_amount,
    ) {
        rendered = true;
    }
    rendered
}

/// The outer edges, in slide pixels, of a solid horizontal or vertical line with flat ends. Rounding
/// these edges, instead of a middle and a width, lets the lines of a table meet at every scale.
fn flat_line_edges(
    layer: &serde_json::Map<String, Value>,
    geometry: &ShapeGeometry,
    [x, y, width, height]: [f64; 4],
) -> Option<[f64; 4]> {
    let ShapeGeometry::Path {
        points,
        closed: false,
    } = geometry
    else {
        return None;
    };
    let [start, end] = points.as_slice() else {
        return None;
    };
    let dashed = matches!(
        layer.get("strokeStyle").and_then(Value::as_str),
        Some("square" | "short" | "long")
    );
    if layer.get("strokeCap").and_then(Value::as_str) != Some("flat")
        || layer.get("strokeEnabled").and_then(Value::as_bool) != Some(true)
        || dashed
    {
        return None;
    }
    let half = leading_number(layer.get("stroke"))?.max(0.0) / 2.0;
    let place = |(px, py): (f32, f32)| {
        (
            x + f64::from(px.clamp(0.0, 1.0)) * width,
            y + f64::from(py.clamp(0.0, 1.0)) * height,
        )
    };
    let (start, end) = (place(*start), place(*end));
    if (start.1 - end.1).abs() < 0.01 {
        let (left, right) = (start.0.min(end.0), start.0.max(end.0));
        Some([left, start.1 - half, right, start.1 + half])
    } else if (start.0 - end.0).abs() < 0.01 {
        let (top, bottom) = (start.1.min(end.1), start.1.max(end.1));
        Some([start.0 - half, top, start.0 + half, bottom])
    } else {
        None
    }
}

fn stroke_color(layer: &serde_json::Map<String, Value>) -> &str {
    layer
        .get("stroke")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split_whitespace()
        .rev()
        .find(|candidate| parse_color(candidate).is_some())
        .or_else(|| {
            layer
                .get("strokeColor")
                .and_then(Value::as_str)
                .filter(|candidate| parse_color(candidate).is_some())
        })
        .unwrap_or("#ffffff")
}

#[allow(clippy::too_many_arguments)]
fn draw_shape_shadow(
    output: &mut RenderTarget,
    layer: &serde_json::Map<String, Value>,
    left: isize,
    top: isize,
    right: isize,
    bottom: isize,
    slide_height: f64,
    opacity: f32,
    geometry: &ShapeGeometry,
    feather_amount: ShapeFeather,
    line_mask: Option<&[(isize, isize, isize, isize)]>,
) -> bool {
    if layer.get("shadowEnabled").and_then(Value::as_bool) != Some(true)
        || !geometry.is_closed()
        || output.width == 0
        || output.height == 0
    {
        return false;
    }

    let target_width = (right - left).max(1) as f32;
    let target_height = (bottom - top).max(1) as f32;
    let scale = output.height as f64 / slide_height.max(1.0);
    let offset = json_number(layer.get("shadowOffset")).unwrap_or(5.0);
    let angle = normalize_degrees(json_number(layer.get("shadowAngle")).unwrap_or(315.0));
    let angle = angle.to_radians();
    // Imported files are not constrained by the editor's 0..80 controls. Keep
    // malformed effect values from allocating multi-gigabyte temporary masks.
    let max_effect_extent = output.width.max(output.height).clamp(1, 512) as f64;
    let offset_pixels = offset * scale;
    let offset_pixels = if offset_pixels.is_finite() {
        offset_pixels.clamp(-max_effect_extent, max_effect_extent)
    } else {
        0.0
    };
    let offset_x = (angle.cos() * offset_pixels).round() as isize;
    let offset_y = (-angle.sin() * offset_pixels).round() as isize;
    let blur_pixels = json_number(layer.get("shadowBlur")).unwrap_or(5.0) * scale;
    let blur_radius = if blur_pixels.is_finite() {
        blur_pixels.clamp(0.0, max_effect_extent).round() as usize
    } else {
        0
    };
    let feather_padding = feather_amount
        .outset((right - left) as f32, (bottom - top) as f32)
        .max(0) as usize;
    let padding_x = blur_radius
        .saturating_add(feather_padding)
        .saturating_add(offset_x.saturating_abs() as usize)
        .saturating_add(1);
    let padding_y = blur_radius
        .saturating_add(feather_padding)
        .saturating_add(offset_y.saturating_abs() as usize)
        .saturating_add(1);
    let shape_width = (right - left).max(1) as usize;
    let shape_height = (bottom - top).max(1) as usize;
    let mask_width = shape_width.saturating_add(padding_x.saturating_mul(2));
    let mask_height = shape_height.saturating_add(padding_y.saturating_mul(2));
    let Some(mask_len) = mask_width.checked_mul(mask_height) else {
        return false;
    };
    let mut mask = vec![0_u8; mask_len];
    let mask_left = left.saturating_sub(padding_x as isize);
    let mask_top = top.saturating_sub(padding_y as isize);
    for y in 0..mask_height {
        let global_y = mask_top.saturating_add(y as isize);
        let local_y = (global_y - top) as f32 / target_height;
        for x in 0..mask_width {
            let global_x = mask_left.saturating_add(x as isize);
            let local_x = (global_x - left) as f32 / target_width;
            let local_x = local_x + 0.5 / target_width;
            let local_y = local_y + 0.5 / target_height;
            let line_visible = line_mask.is_none_or(|rects| {
                rects.iter().any(|&(l, t, r, b)| {
                    global_x - left >= l
                        && global_x - left < r
                        && global_y - top >= t
                        && global_y - top < b
                })
            });
            if line_visible {
                mask[y * mask_width + x] = (shape_feather_alpha(
                    geometry,
                    local_x,
                    local_y,
                    target_width,
                    target_height,
                    feather_amount,
                ) * 255.0)
                    .round() as u8;
            }
        }
    }

    let blurred = blur_alpha_mask(&mask, mask_width, mask_height, blur_radius);
    let mut shadow_color = layer
        .get("shadowColor")
        .and_then(Value::as_str)
        .and_then(parse_color)
        .unwrap_or([0, 0, 0, 255]);
    shadow_color[3] = (shadow_color[3] as f32
        * (json_number(layer.get("shadowOpacity"))
            .unwrap_or(75.0)
            .clamp(0.0, 100.0) as f32
            / 100.0))
        .round() as u8;
    let mut rendered = false;
    for y in 0..mask_height {
        for x in 0..mask_width {
            let coverage = blurred[y * mask_width + x];
            if coverage == 0 {
                continue;
            }
            let target_x = mask_left
                .saturating_add(x as isize)
                .saturating_add(offset_x);
            let target_y = mask_top.saturating_add(y as isize).saturating_add(offset_y);
            if target_x < 0
                || target_y < 0
                || target_x >= output.width as isize
                || target_y >= output.height as isize
            {
                continue;
            }
            let mut covered_color = shadow_color;
            covered_color[3] = ((covered_color[3] as u16 * coverage as u16 + 127) / 255) as u8;
            blend_pixel(
                output.pixels,
                output.width,
                target_x as usize,
                target_y as usize,
                covered_color,
                opacity,
            );
            rendered = true;
        }
    }
    rendered
}

fn draw_slide_media(
    output: &mut RenderTarget,
    layer: &serde_json::Map<String, Value>,
    slide_width: f64,
    slide_height: f64,
    renderer: &mut NativeRenderRuntime,
) -> bool {
    let bounds = layer.get("bounds").and_then(Value::as_object);
    let x = bounds
        .and_then(|value| json_number(value.get("x")))
        .unwrap_or(0.0);
    let y = bounds
        .and_then(|value| json_number(value.get("y")))
        .unwrap_or(0.0);
    let width = bounds
        .and_then(|value| json_number(value.get("width")))
        .unwrap_or(slide_width);
    let height = bounds
        .and_then(|value| json_number(value.get("height")))
        .unwrap_or(slide_height);
    if width <= 0.0 || height <= 0.0 {
        return false;
    }
    let left = (x / slide_width * output.width as f64).round() as isize;
    let top = (y / slide_height * output.height as f64).round() as isize;
    let right = ((x + width) / slide_width * output.width as f64).round() as isize;
    let bottom = ((y + height) / slide_height * output.height as f64).round() as isize;
    draw_slide_media_in_bounds(
        output,
        layer,
        left,
        top,
        right,
        bottom,
        renderer,
        None,
        (width, height),
        output.width as f64 / slide_width,
        output.height as f64 / slide_height,
        ShapeFeather::NONE,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_slide_media_in_bounds(
    output: &mut RenderTarget,
    layer: &serde_json::Map<String, Value>,
    left: isize,
    top: isize,
    right: isize,
    bottom: isize,
    renderer: &mut NativeRenderRuntime,
    shape: Option<&ShapeGeometry>,
    object_size: (f64, f64),
    crop_scale_x: f64,
    crop_scale_y: f64,
    feather_amount: ShapeFeather,
) -> bool {
    let width = (right - left).max(1) as usize;
    let height = (bottom - top).max(1) as usize;
    let ndi = layer.get("fillType").and_then(Value::as_str) == Some("ndi");
    let web = layer.get("fillType").and_then(Value::as_str) == Some("web");
    let is_video = layer
        .get("mediaType")
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case("video"))
        || layer
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case("video"));
    let mut playback_opacity = 1.0;
    let mut photo = None;
    let mut moves = false;
    let image = if ndi {
        output.dynamic_media = true;
        let frame = live_input_frame(layer, renderer);
        renderer.input_pending |= frame.is_none();
        frame
    } else if web {
        output.dynamic_media |= !renderer.still;
        layer.get("webUrl").and_then(Value::as_str).and_then(|url| {
            // Browser layout follows the object's size in slide units, including in a thumbnail.
            let (width, height) = object_size;
            let (max_width, max_height) = crate::web_capture::MAX_SIZE;
            let scale = (f64::from(max_width) / width)
                .min(f64::from(max_height) / height)
                .min(1.);
            crate::web_capture::frame(
                url,
                (width * scale).round().max(1.) as u32,
                (height * scale).round().max(1.) as u32,
            )
            .ok()
            .flatten()
        })
    } else if let Some(path) = media_layer_path(layer) {
        if is_video {
            let decoding = VideoDecoding {
                hardware_disabled: layer.get("mediaHardwareDecoding").and_then(Value::as_str)
                    == Some("disabled"),
                turned: quarter_turned(layer.get("mediaRotation")),
            };
            if let Some(instance) = layer.get("propVideoInstance").and_then(Value::as_str) {
                let (frame, opacity) =
                    native_fill_playback::prop_video(renderer, &path, instance, layer, decoding)
                        .unwrap_or((None, 0.));
                playback_opacity = opacity;
                frame
            } else {
                let frame = match renderer.video_frame_with_clock(
                    &path,
                    layer.get("mediaPlaybackState").and_then(Value::as_object),
                    decoding,
                ) {
                    Ok(frame) => frame,
                    Err(_) if renderer.static_images && !path.exists() => return false,
                    Err(_) => None,
                };
                playback_opacity = native_fill_playback::opacity(renderer, &path, layer, "media");
                frame
            }
        } else {
            let frame = if effects_animate(layer.get("mediaEffects")) {
                let side = [output.width, output.height, width, height]
                    .into_iter()
                    .max();
                renderer.image_frame_for_effects(&path, side.unwrap_or(0) as u32)
            } else {
                renderer.image_frame(&path)
            };
            match frame {
                Ok(frame) => {
                    output.dynamic_media |= frame.dynamic;
                    moves = frame.dynamic;
                    photo = Some(path);
                    Some(frame.image)
                }
                // Stills decode local images synchronously, so waiting does not bring back a failed read.
                Err(_) if renderer.static_images => return false,
                Err(_) => None,
            }
        }
    } else {
        // A pending download already keeps a still waiting. Any other unresolved path is final there.
        if renderer.still {
            return false;
        }
        output.dynamic_media |= media_layer_has_source(layer);
        None
    };
    let Some(image) = image else {
        output.dynamic_media = true;
        return false;
    };
    let Some((image, animated)) =
        adjusted_object_media_image(&image, layer, "media", renderer, photo.as_deref())
    else {
        return false;
    };
    output.dynamic_media |= animated && !renderer.still;
    moves |= animated;
    let scale = layer
        .get("mediaScale")
        .and_then(Value::as_str)
        .unwrap_or("Scale to Fit");
    let alignment = layer
        .get("mediaAlignment")
        .and_then(Value::as_str)
        .unwrap_or("Middle Center");
    let opacity = (json_number(layer.get("opacity"))
        .unwrap_or(100.0)
        .clamp(0.0, 100.0)
        / 100.0
        * playback_opacity) as f32;
    if opacity <= 0.0 {
        return true;
    }
    paint_image_in_rect(
        PixelSurface {
            pixels: output.pixels,
            width: output.width,
            height: output.height,
        },
        &image,
        ImageRect {
            left,
            top,
            target_width: width,
            target_height: height,
        },
        ImageStyle {
            scale,
            alignment,
            opacity,
            layer,
            shape,
            crop_scale_x,
            crop_scale_y,
            picture_size: None,
            feather_amount,
            filter: if is_video || ndi || moves {
                image::imageops::FilterType::Triangle
            } else {
                image::imageops::FilterType::Lanczos3
            },
        },
    );
    true
}

/// Video inputs reuse the live-input fill; the layer carries either an NDI or a camera source.
fn live_input_frame(
    layer: &serde_json::Map<String, Value>,
    renderer: &NativeRenderRuntime,
) -> Option<Arc<DynamicImage>> {
    if let Some(source) = layer.get("cameraSource") {
        let source = serde_json::from_value(source.clone()).ok()?;
        match &renderer.camera_preview {
            Some(preview) => preview.frame(&source),
            None => crate::camera_input::frame(&source),
        }
    } else {
        let source = serde_json::from_value(layer.get("ndiSource")?.clone()).ok()?;
        crate::ndi_input::frame(&source)
    }
    .ok()
    .flatten()
}

fn media_layer_path(layer: &serde_json::Map<String, Value>) -> Option<PathBuf> {
    [
        "sourcePath",
        "mediaSourcePath",
        "mediaPath",
        "mediaUrl",
        "sourceUrl",
    ]
    .into_iter()
    .filter_map(|key| layer.get(key))
    .find_map(local_media_path)
}

fn media_layer_has_source(layer: &serde_json::Map<String, Value>) -> bool {
    [
        "sourcePath",
        "mediaSourcePath",
        "mediaPath",
        "mediaUrl",
        "sourceUrl",
    ]
    .into_iter()
    .filter_map(|key| layer.get(key))
    .any(|value| {
        value
            .as_str()
            .is_some_and(|source| !source.trim().is_empty())
    })
}

fn text_media_fill_has_source(style: &serde_json::Map<String, Value>) -> bool {
    ["mediaFillSourcePath", "mediaFillUrl"]
        .into_iter()
        .filter_map(|key| style.get(key))
        .any(|value| {
            value
                .as_str()
                .is_some_and(|source| !source.trim().is_empty())
        })
}

/// Flips a picture, then turns it when `rotation` is 90 or 270 degrees. Other angles are left to the caller.
fn flip_and_quarter_turn(
    mut picture: image::RgbaImage,
    flip_x: bool,
    flip_y: bool,
    rotation: f64,
) -> image::RgbaImage {
    if flip_x {
        image::imageops::flip_horizontal_in_place(&mut picture);
    }
    if flip_y {
        image::imageops::flip_vertical_in_place(&mut picture);
    }
    if rotation == 90.0 {
        image::imageops::rotate90(&picture)
    } else if rotation == 270.0 {
        image::imageops::rotate270(&picture)
    } else {
        picture
    }
}

/// Decoded videos and tiles have whole pixel sizes, which leaves a fitted picture of the same shape up to
/// one pixel short of the edge. Stretching over that gap keeps the backdrop from showing through.
fn fitted_side(length: f64, target: usize) -> usize {
    let length = length.round().max(1.0) as usize;
    if length + 1 >= target {
        target.max(1)
    } else {
        length
    }
}

fn paint_image_in_rect(
    PixelSurface {
        pixels,
        width,
        height,
    }: PixelSurface<'_>,
    image: &DynamicImage,
    ImageRect {
        left,
        top,
        target_width,
        target_height,
    }: ImageRect,
    ImageStyle {
        scale,
        alignment,
        opacity,
        layer,
        shape,
        crop_scale_x,
        crop_scale_y,
        picture_size,
        feather_amount,
        filter,
    }: ImageStyle<'_>,
) {
    let target_width_f = target_width.max(1) as f64;
    let target_height_f = target_height.max(1) as f64;
    let rotation = json_number(layer.get("mediaRotation"))
        .map(normalize_degrees)
        .unwrap_or(0.0);
    // A quarter turn swaps the sides, so the turned picture is what has to fit the target.
    let quarter_turn = rotation == 90.0 || rotation == 270.0;
    let upright = |width, height| {
        if quarter_turn {
            (height, width)
        } else {
            (width, height)
        }
    };
    let (source_width, source_height) = upright(image.width().max(1), image.height().max(1));
    let (source_width, source_height) = (f64::from(source_width), f64::from(source_height));
    let normalized_scale = scale.to_ascii_lowercase();
    let fit = if normalized_scale.contains("stretch") {
        "stretch"
    } else if normalized_scale.contains("fill") {
        "fill"
    } else {
        "fit"
    };
    let factor = if fit == "fill" {
        (target_width_f / source_width).max(target_height_f / source_height)
    } else if fit == "fit" {
        (target_width_f / source_width).min(target_height_f / source_height)
    } else {
        1.0
    };
    let rendered_width = if fit == "stretch" {
        target_width
    } else if fit == "fit" {
        fitted_side(source_width * factor, target_width)
    } else {
        (source_width * factor).round().max(1.0) as usize
    };
    let rendered_height = if fit == "stretch" {
        target_height
    } else if fit == "fit" {
        fitted_side(source_height * factor, target_height)
    } else {
        (source_height * factor).round().max(1.0) as usize
    };
    // The usual rectangular video fill needs neither an alpha plane nor per-pixel transforms.
    if filter == image::imageops::FilterType::Triangle
        && opacity == 1.0
        && matches!(shape, None | Some(ShapeGeometry::Rectangle))
        && feather_amount.amount == 0.0
        && rendered_width >= target_width
        && rendered_height >= target_height
        && left >= 0
        && top >= 0
        && left as usize + target_width <= width
        && top as usize + target_height <= height
        && rotation == 0.0
        && ["mediaCrop", "mediaFlipX", "mediaFlipY"]
            .iter()
            .all(|key| layer.get(*key) != Some(&Value::Bool(true)))
    {
        let start = (top as usize * width + left as usize) * 4;
        let size = (image.width() as usize, image.height() as usize);
        let centered = |rendered: usize, target: usize, vertical| {
            ((rendered - target) as f64 * alignment_factor(alignment, vertical)).round() as usize
        };
        let part = ScaledPart {
            scaled: (rendered_width, rendered_height),
            offset: (
                centered(rendered_width, target_width, false),
                centered(rendered_height, target_height, true),
            ),
            size: (target_width, target_height),
        };
        match image {
            DynamicImage::ImageRgb8(rgb) if size == part.size => {
                for (y, row) in rgb.as_raw().chunks_exact(target_width * 3).enumerate() {
                    let start = start + y * width * 4;
                    write_opaque_rgb(&mut pixels[start..start + target_width * 4], row);
                }
                return;
            }
            DynamicImage::ImageRgb8(rgb) => {
                paint_scaled::<3>(&mut pixels[start..], width * 4, rgb, size, part);
                return;
            }
            DynamicImage::ImageRgba8(rgba) if (rendered_width, rendered_height) == size => {
                let first = top as usize * width * 4;
                let rows = &mut pixels[first..first + target_height * width * 4];
                for_each_row(rows, width * 4, |y, row| {
                    let from = ((part.offset.1 + y) * size.0 + part.offset.0) * 4;
                    let source = &rgba.as_raw()[from..from + target_width * 4];
                    let row = &mut row[left as usize * 4..][..target_width * 4];
                    for (pixel, &[red, green, blue, alpha]) in row
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(source.as_chunks::<4>().0)
                    {
                        blend_over(pixel, [blue, green, red, alpha], 1.);
                    }
                });
                return;
            }
            // Enlarging is faster below, where it needs no filter over more pixels.
            DynamicImage::ImageRgba8(rgba)
                if rendered_width < size.0 && rendered_height < size.1 =>
            {
                paint_scaled::<4>(&mut pixels[start..], width * 4, rgba, size, part);
                return;
            }
            _ => {}
        }
    }
    let source = borrowed_rgba(image);
    let (resized_width, resized_height) = upright(rendered_width as u32, rendered_height as u32);
    let flip_x = layer
        .get("mediaFlipX")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let flip_y = layer
        .get("mediaFlipY")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let orient = |picture| flip_and_quarter_turn(picture, flip_x, flip_y, rotation);
    // Enlarging with the triangle filter reads at most four source pixels, so the visible pixels are
    // read directly instead of scaling the whole picture first.
    let enlarged = filter == image::imageops::FilterType::Triangle
        && resized_width >= source.width()
        && resized_height >= source.height();
    let resized = (!enlarged).then(|| {
        orient(scale_picture(
            &source,
            resized_width,
            resized_height,
            filter,
        ))
    });
    let sampler = View::of(&source);
    let (step_x, step_y) = (
        source.width() as f32 / resized_width as f32,
        source.height() as f32 / resized_height as f32,
    );
    let rendered_pixel = |x: isize, y: isize| {
        if let Some(resized) = &resized {
            return resized.get_pixel(x as u32, y as u32).0;
        }
        // The place in the picture before `flip_and_quarter_turn`.
        let (last_x, last_y) = (resized_width as isize - 1, resized_height as isize - 1);
        let (x, y) = if rotation == 90.0 {
            (y, last_y - x)
        } else if rotation == 270.0 {
            (last_x - y, x)
        } else {
            (x, y)
        };
        let x = if flip_x { last_x - x } else { x };
        let y = if flip_y { last_y - y } else { y };
        lanes::to_bytes(sampler.sample((x as f32 + 0.5) * step_x, (y as f32 + 0.5) * step_y))
    };
    let backdrop = (normalized_scale.contains("blur")
        && (rendered_width < target_width || rendered_height < target_height))
        .then(|| {
            let (width, height) = upright(target_width as u32, target_height as u32);
            orient(scale_blur_backdrop(image, width, height))
        });
    let alignment_x = alignment_factor(alignment, false);
    let alignment_y = alignment_factor(alignment, true);
    let rendered_left = left
        + ((target_width as isize - rendered_width as isize) as f64 * alignment_x).round() as isize;
    let rendered_top = top
        + ((target_height as isize - rendered_height as isize) as f64 * alignment_y).round()
            as isize;
    let (crop_scale_x, crop_scale_y) =
        picture_size.map_or((crop_scale_x, crop_scale_y), |(width, height)| {
            let (width, height) = upright(width.max(1), height.max(1));
            (
                rendered_width as f64 / f64::from(width),
                rendered_height as f64 / f64::from(height),
            )
        });
    let crop = if layer
        .get("mediaCrop")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        (
            (json_number(layer.get("mediaCropTop"))
                .unwrap_or(0.0)
                .max(0.0)
                * crop_scale_y)
                .round() as usize,
            (json_number(layer.get("mediaCropRight"))
                .unwrap_or(0.0)
                .max(0.0)
                * crop_scale_x)
                .round() as usize,
            (json_number(layer.get("mediaCropBottom"))
                .unwrap_or(0.0)
                .max(0.0)
                * crop_scale_y)
                .round() as usize,
            (json_number(layer.get("mediaCropLeft"))
                .unwrap_or(0.0)
                .max(0.0)
                * crop_scale_x)
                .round() as usize,
        )
    } else {
        (0, 0, 0, 0)
    };
    // The sides are those of the picture as shown, and a half turn is made while it is painted.
    let (picture_crop, object_crop) = match picture_size {
        None => ((0, 0, 0, 0), crop),
        Some(_) if rotation == 180.0 => ((crop.2, crop.3, crop.0, crop.1), (0, 0, 0, 0)),
        Some(_) => (crop, (0, 0, 0, 0)),
    };
    let outset = if shape.is_some() {
        feather_amount.outset(target_width as f32, target_height as f32)
    } else {
        0
    };
    let radians = if quarter_turn {
        0.0
    } else {
        rotation.to_radians()
    };
    let cos = radians.cos() as f32;
    let sin = radians.sin() as f32;
    let center_x = target_width as f32 * 0.5;
    let center_y = target_height as f32 * 0.5;
    let whole_rectangle = match shape {
        None => true,
        Some(ShapeGeometry::Rectangle) => feather_amount.amount == 0.0,
        Some(_) => false,
    };
    let plain = radians == 0.0 && whole_rectangle && backdrop.is_none() && crop == (0, 0, 0, 0);
    let start = rendered_left.max(left).max(0);
    let end = (rendered_left + rendered_width as isize)
        .min(left + target_width as isize)
        .min(width as isize);
    // Without a turn every row reads the same columns, so a row is mixed from two source rows first.
    let columns = (plain && enlarged && !quarter_turn && start < end).then(|| {
        (start..end)
            .map(|x| {
                let x = (x - rendered_left) as usize;
                let x = if flip_x { rendered_width - 1 - x } else { x };
                source_pair(x, step_x, source.width() as usize)
            })
            .collect::<Vec<_>>()
    });
    let first = (top - outset).clamp(0, height as isize) as usize;
    let last =
        (top + target_height as isize + outset).clamp(first as isize, height as isize) as usize;
    for_each_row(
        &mut pixels[first * width * 4..last * width * 4],
        width * 4,
        |row, pixels| {
            let target_y = (first + row) as isize;
            if plain {
                let y = target_y - rendered_top;
                if !(0..rendered_height as isize).contains(&y) {
                    return;
                }
                if let Some(columns) = &columns {
                    let y = y as usize;
                    let y = if flip_y { rendered_height - 1 - y } else { y };
                    let pixels = &mut pixels[start as usize * 4..end as usize * 4];
                    enlarge_row(pixels, &source, columns, y, step_y, opacity);
                    return;
                }
                for target_x in start..end {
                    let [red, green, blue, alpha] = rendered_pixel(target_x - rendered_left, y);
                    blend_pixel(
                        pixels,
                        width,
                        target_x as usize,
                        0,
                        [blue, green, red, alpha],
                        opacity,
                    );
                }
                return;
            }
            for target_x in
                (left - outset).max(0)..(left + target_width as isize + outset).min(width as isize)
            {
                let local_x = target_x - left;
                let local_y = target_y - top;
                let edge_x = local_x.clamp(0, target_width as isize - 1);
                let edge_y = local_y.clamp(0, target_height as isize - 1);
                if edge_x < object_crop.3 as isize
                    || edge_x + object_crop.1 as isize >= target_width as isize
                    || edge_y < object_crop.0 as isize
                    || edge_y + object_crop.2 as isize >= target_height as isize
                {
                    continue;
                }
                let feather = shape.map_or(1.0, |geometry| {
                    shape_feather_alpha(
                        geometry,
                        (local_x as f32 + 0.5) / target_width as f32,
                        (local_y as f32 + 0.5) / target_height as f32,
                        target_width as f32,
                        target_height as f32,
                        feather_amount,
                    )
                });
                if feather <= 0.0 {
                    continue;
                }
                let dx = edge_x as f32 + 0.5 - center_x;
                let dy = edge_y as f32 + 0.5 - center_y;
                let rotated_x = whole(dx * cos + dy * sin + center_x) as isize;
                let rotated_y = whole(-dx * sin + dy * cos + center_y) as isize;
                let background = backdrop
                    .as_ref()
                    .filter(|_| {
                        (0..target_width as isize).contains(&rotated_x)
                            && (0..target_height as isize).contains(&rotated_y)
                    })
                    .map(|backdrop| *backdrop.get_pixel(rotated_x as u32, rotated_y as u32));
                let source_x = rotated_x - (rendered_left - left);
                let source_y = rotated_y - (rendered_top - top);
                let foreground = ((picture_crop.3 as isize
                    ..rendered_width as isize - picture_crop.1 as isize)
                    .contains(&source_x)
                    && (picture_crop.0 as isize
                        ..rendered_height as isize - picture_crop.2 as isize)
                        .contains(&source_y))
                .then(|| image::Rgba(rendered_pixel(source_x, source_y)));
                let color = match (background, foreground) {
                    (Some(mut background), Some(foreground)) => {
                        image::Pixel::blend(&mut background, &foreground);
                        background
                    }
                    (Some(pixel), None) | (None, Some(pixel)) => pixel,
                    (None, None) => continue,
                };
                let [red, green, blue, alpha] = color.0;
                blend_pixel(
                    pixels,
                    width,
                    target_x as usize,
                    0,
                    [blue, green, red, (alpha as f32 * feather).round() as u8],
                    opacity,
                );
            }
        },
    );
}

/// The two source positions that an enlarged position lies between, and how far it is to the second.
fn source_pair(position: usize, step: f32, length: usize) -> (usize, usize, f32) {
    let place = (position as f32 + 0.5) * step - 0.5;
    let whole = place.floor();
    let last = length - 1;
    let first = whole.max(0.) as usize;
    let second = (whole + 1.).max(0.) as usize;
    (first.min(last), second.min(last), place - whole)
}

/// `blend_pixel` for pictures that are mostly opaque.
#[inline(always)]
fn blend_over(pixel: &mut [u8; 4], color: [u8; 4], opacity: f32) {
    if color[3] == 255 && opacity == 1. {
        *pixel = color;
    } else {
        blend_pixel(pixel, 1, 0, 0, color, opacity);
    }
}

fn enlarge_row(
    pixels: &mut [u8],
    source: &image::RgbaImage,
    columns: &[(usize, usize, f32)],
    y: usize,
    step: f32,
    opacity: f32,
) {
    let (above, below, mix) = source_pair(y, step, source.height() as usize);
    // A mirrored row runs from right to left.
    let (one, other) = (columns[0], columns[columns.len() - 1]);
    let left = one.0.min(other.0);
    let right = one.1.max(other.1) + 1;
    let width = source.width() as usize;
    let part = |y: usize| &source.as_raw().as_chunks::<4>().0[y * width + left..y * width + right];
    let row: Vec<[f32; 4]> = part(above)
        .iter()
        .zip(part(below))
        .map(|(above, below)| lanes::mix(lanes::from_bytes(*above), lanes::from_bytes(*below), mix))
        .collect();
    for (pixel, &(first, second, mix)) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(columns) {
        let color = lanes::mix(row[first - left], row[second - left], mix);
        let [red, green, blue, alpha] = lanes::to_bytes(color);
        blend_over(pixel, [blue, green, red, alpha], opacity);
    }
}

fn alignment_factor(alignment: &str, vertical: bool) -> f64 {
    let lower = alignment.to_ascii_lowercase();
    if vertical {
        if lower.contains("top") {
            0.0
        } else if lower.contains("bottom") {
            1.0
        } else {
            0.5
        }
    } else if lower.contains("left") {
        0.0
    } else if lower.contains("right") {
        1.0
    } else {
        0.5
    }
}

fn shape_fill_css(layer: &serde_json::Map<String, Value>) -> String {
    let fill_type = layer.get("fillType").and_then(Value::as_str);
    if fill_type.is_some_and(|value| value.eq_ignore_ascii_case("gradient")) {
        if let Some(fill) = layer.get("fill").and_then(Value::as_str) {
            if parse_linear_gradient(fill).is_some() {
                return fill.to_string();
            }
        }
        let colors = layer
            .get("fillColors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        let first = colors.first().copied().unwrap_or("#0b63f6");
        let second = colors.get(1).copied().unwrap_or({
            if colors.is_empty() {
                "#14c8e8"
            } else {
                first
            }
        });
        let angle = shape_gradient_css_angle(layer);
        return format!("linear-gradient({angle}deg, {first}, {second})");
    }
    if fill_type.is_some_and(|value| {
        value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("background-effect")
    }) {
        return "transparent".to_string();
    }
    if let Some(fill) = layer.get("fill").and_then(Value::as_str) {
        if !fill.trim().is_empty() {
            return fill.to_string();
        }
    }
    if let Some(colors) = layer.get("fillColors").and_then(Value::as_array) {
        let colors = colors.iter().filter_map(Value::as_str).collect::<Vec<_>>();
        if let Some(first) = colors.first() {
            let second = colors.get(1).copied().unwrap_or(first);
            let angle = shape_gradient_css_angle(layer);
            return format!("linear-gradient({angle}deg, {first}, {second})");
        }
    }
    "rgba(255,255,255,0.2)".to_string()
}

/// `fillAngle` keeps ProPresenter's shape gradient angle, counter-clockwise from the right (0° runs left to right,
/// 90° bottom to top, verified against ProPresenter 21.4.2 renders); CSS gradients measure clockwise from the top.
fn shape_gradient_css_angle(layer: &serde_json::Map<String, Value>) -> f64 {
    (90.0 - json_number(layer.get("fillAngle")).unwrap_or(0.0)).rem_euclid(360.0)
}

#[derive(Clone, Copy, Debug, Default)]
struct ShapeFeather {
    amount: f32,
    style: u8,
}

impl ShapeFeather {
    const NONE: Self = Self {
        amount: 0.0,
        style: 0,
    };

    fn outset(self, width: f32, height: f32) -> isize {
        if self.style == 0 {
            return 0;
        }
        let p = (self.amount / 100.0).clamp(0.0, 1.0);
        let radius = width.min(height) * (0.29 + 0.17 * p) * p;
        (radius * if self.style == 1 { 0.925 } else { 1.85 }).ceil() as isize
    }
}

fn shape_feather_amount(layer: &serde_json::Map<String, Value>) -> ShapeFeather {
    if layer.get("featheringEnabled").and_then(Value::as_bool) != Some(true) {
        return ShapeFeather::NONE;
    }
    ShapeFeather {
        amount: json_number(layer.get("featheringAmount"))
            .unwrap_or(0.0)
            .clamp(0.0, 100.0) as f32,
        style: match layer.get("featheringStyle").and_then(Value::as_str) {
            Some("center") => 1,
            Some("outside") => 2,
            _ => 0,
        },
    }
}

fn shape_feather_alpha(
    geometry: &ShapeGeometry,
    local_x: f32,
    local_y: f32,
    target_width: f32,
    target_height: f32,
    feather: ShapeFeather,
) -> f32 {
    let percent = (feather.amount / 100.0).clamp(0.0, 1.0);
    if percent <= 0.0 {
        return if geometry.contains(local_x, local_y) {
            1.0
        } else {
            0.0
        };
    }

    let feather_width = target_width.min(target_height) * (0.29 + 0.17 * percent) * percent;
    if feather_width <= f32::EPSILON {
        return 1.0;
    }
    let mut edge_distance =
        shape_edge_distance(geometry, local_x, local_y, target_width, target_height);
    let rectangular = matches!(
        geometry,
        ShapeGeometry::Rectangle | ShapeGeometry::RoundedRectangle { .. }
    );
    let edge_inset = if rectangular {
        feather_width * 0.85 * percent
    } else {
        0.0
    };
    let start_distance = if rectangular {
        edge_inset
    } else {
        feather_width * 0.24
    };
    let max_inset = (target_width.min(target_height) * 0.5 - 1.0).max(0.0);
    let full_distance =
        (edge_inset + feather_width * if rectangular { 1.0 } else { 1.28 }).min(max_inset);
    edge_distance += match feather.style {
        1 => (start_distance + full_distance) / 2.0,
        2 => full_distance,
        _ => 0.0,
    };
    if full_distance <= start_distance {
        return if edge_distance >= full_distance {
            1.0
        } else {
            0.0
        };
    }
    let progress =
        ((edge_distance - start_distance) / (full_distance - start_distance)).clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

fn shape_edge_distance(
    geometry: &ShapeGeometry,
    local_x: f32,
    local_y: f32,
    target_width: f32,
    target_height: f32,
) -> f32 {
    match geometry {
        ShapeGeometry::Rectangle => (local_x * target_width)
            .min((1.0 - local_x) * target_width)
            .min(local_y * target_height)
            .min((1.0 - local_y) * target_height),
        ShapeGeometry::RoundedRectangle { radius_x, radius_y } => {
            let radius_x_pixels = radius_x * target_width;
            let radius_y_pixels = radius_y * target_height;
            let corner_x = if local_x < *radius_x {
                *radius_x
            } else if local_x > 1.0 - *radius_x {
                1.0 - *radius_x
            } else {
                return (local_x * target_width)
                    .min((1.0 - local_x) * target_width)
                    .min(local_y * target_height)
                    .min((1.0 - local_y) * target_height);
            };
            let corner_y = if local_y < *radius_y {
                *radius_y
            } else if local_y > 1.0 - *radius_y {
                1.0 - *radius_y
            } else {
                return (local_x * target_width)
                    .min((1.0 - local_x) * target_width)
                    .min(local_y * target_height)
                    .min((1.0 - local_y) * target_height);
            };
            let distance_x = (local_x - corner_x) * target_width;
            let distance_y = (local_y - corner_y) * target_height;
            let normalized = (distance_x / radius_x_pixels.max(f32::EPSILON)).powi(2)
                + (distance_y / radius_y_pixels.max(f32::EPSILON)).powi(2);
            (1.0 - normalized.sqrt()) * radius_x_pixels.min(radius_y_pixels).max(1.0)
        }
        ShapeGeometry::Ellipse => {
            let dx = (local_x - 0.5) / 0.5;
            let dy = (local_y - 0.5) / 0.5;
            (1.0 - (dx * dx + dy * dy).sqrt()) * target_width.min(target_height) * 0.5
        }
        ShapeGeometry::Polygon(points) | ShapeGeometry::Path { points, .. } => {
            points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .map(|(start, end)| {
                    point_segment_distance(
                        local_x * target_width,
                        local_y * target_height,
                        start.0 * target_width,
                        start.1 * target_height,
                        end.0 * target_width,
                        end.1 * target_height,
                    )
                })
                .fold(f32::INFINITY, f32::min)
                * if geometry.contains(local_x, local_y) {
                    1.0
                } else {
                    -1.0
                }
        }
    }
}

fn point_segment_distance(
    point_x: f32,
    point_y: f32,
    start_x: f32,
    start_y: f32,
    end_x: f32,
    end_y: f32,
) -> f32 {
    let delta_x = end_x - start_x;
    let delta_y = end_y - start_y;
    let length_squared = delta_x * delta_x + delta_y * delta_y;
    let projection = if length_squared <= f32::EPSILON {
        0.0
    } else {
        ((point_x - start_x) * delta_x + (point_y - start_y) * delta_y) / length_squared
    }
    .clamp(0.0, 1.0);
    let closest_x = start_x + projection * delta_x;
    let closest_y = start_y + projection * delta_y;
    ((point_x - closest_x).powi(2) + (point_y - closest_y).powi(2)).sqrt()
}

pub(crate) fn leading_number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_str).and_then(|value| {
        let end = value
            .char_indices()
            .find(|(_, character)| {
                !character.is_ascii_digit() && *character != '.' && *character != '-'
            })
            .map(|(index, _)| index)
            .unwrap_or(value.len());
        value[..end].trim().parse::<f64>().ok()
    })
}

fn blur_alpha_mask(mask: &[u8], width: usize, height: usize, radius: usize) -> Vec<u8> {
    if radius == 0 || width == 0 || height == 0 {
        return mask.to_vec();
    }
    let mut horizontal = vec![0_u8; mask.len()];
    let mut output = vec![0_u8; mask.len()];
    let mut prefix = vec![0_usize; width.saturating_add(1)];
    for y in 0..height {
        prefix[0] = 0;
        for x in 0..width {
            prefix[x + 1] = prefix[x] + mask[y * width + x] as usize;
        }
        for x in 0..width {
            let start = x.saturating_sub(radius);
            let end = (x + radius + 1).min(width);
            let sum = prefix[end] - prefix[start];
            horizontal[y * width + x] = (sum / (end - start).max(1)) as u8;
        }
    }
    prefix.resize(height.saturating_add(1), 0);
    for x in 0..width {
        prefix[0] = 0;
        for y in 0..height {
            prefix[y + 1] = prefix[y] + horizontal[y * width + x] as usize;
        }
        for y in 0..height {
            let start = y.saturating_sub(radius);
            let end = (y + radius + 1).min(height);
            let sum = prefix[end] - prefix[start];
            output[y * width + x] = (sum / (end - start).max(1)) as u8;
        }
    }
    output
}

/// Blurs or inverts the composited backdrop inside a shape, like ProPresenter's background effect fill.
#[allow(clippy::too_many_arguments)]
fn paint_shape_background_effect(
    output: &mut RenderTarget,
    source: &serde_json::Map<String, Value>,
    left: isize,
    top: isize,
    right: isize,
    bottom: isize,
    opacity: f32,
    geometry: &ShapeGeometry,
    feather_amount: ShapeFeather,
    scale: f64,
) -> bool {
    if source.get("fillType").and_then(Value::as_str) != Some("background-effect") {
        return false;
    }
    let blur = match source.get("backgroundEffect").and_then(Value::as_str) {
        Some("invert") => None,
        Some("blur") => {
            let (Some(amount), Some(saturation)) = (
                json_number(source.get("backgroundBlurAmount")),
                json_number(source.get("backgroundBlurSaturation")),
            ) else {
                return false;
            };
            Some((
                (amount.max(0.0) * scale).round().min(256.0) as usize,
                (saturation.max(0.0) / 100.0) as f32,
            ))
        }
        _ => return false,
    };
    let width = (right - left).max(0) as usize;
    let height = (bottom - top).max(0) as usize;
    if width == 0 || height == 0 {
        return false;
    }
    let outset = feather_amount.outset(width as f32, height as f32);
    let mask_width = width + 2 * outset as usize;
    let mask_height = height + 2 * outset as usize;
    let mut coverage = vec![0_u8; mask_width * mask_height * 4];
    paint_shape_css(
        PixelSurface {
            pixels: &mut coverage,
            width: mask_width,
            height: mask_height,
        },
        ShapeBounds {
            left: outset,
            top: outset,
            right: width as isize + outset,
            bottom: height as isize + outset,
        },
        ShapeFill {
            css: "#ffffff",
            opacity,
            geometry,
            feather_amount,
        },
    );
    let coverage = coverage
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[3])
        .collect::<Vec<_>>();
    crate::native_render::paint_backdrop_effect(
        output.pixels,
        output.width,
        output.height,
        &coverage,
        mask_width,
        mask_height,
        left - outset,
        top - outset,
        blur,
    )
}

fn paint_shape_css(
    PixelSurface {
        pixels,
        width,
        height,
    }: PixelSurface<'_>,
    ShapeBounds {
        left,
        top,
        right,
        bottom,
    }: ShapeBounds,
    ShapeFill {
        css,
        opacity,
        geometry,
        feather_amount,
    }: ShapeFill<'_>,
) {
    let gradient = parse_linear_gradient(css);
    let color = if gradient.is_none() {
        Some(parse_color(css).unwrap_or([0, 0, 0, 0]))
    } else {
        None
    };
    let rect_width = (right - left).max(1) as f32;
    let rect_height = (bottom - top).max(1) as f32;
    let angle = gradient
        .as_ref()
        .map_or(0.0, |gradient| gradient.1)
        .to_radians();
    let dx = angle.sin();
    let dy = -angle.cos();
    let span = rect_width * dx.abs() + rect_height * dy.abs();
    let outset = feather_amount.outset(rect_width, rect_height);
    for y in (top - outset).max(0)..(bottom + outset).min(height as isize) {
        for x in (left - outset).max(0)..(right + outset).min(width as isize) {
            let local_x = (x - left) as f32 / rect_width;
            let local_y = (y - top) as f32 / rect_height;
            let color = color.unwrap_or_else(|| {
                let gradient = gradient.as_ref().unwrap();
                let (offset_x, offset_y) =
                    ((local_x - 0.5) * rect_width, (local_y - 0.5) * rect_height);
                let amount = (offset_x * dx + offset_y * dy) / span + 0.5;
                positioned_gradient_color(&gradient.0, amount.clamp(0.0, 1.0))
            });
            let feather = shape_feather_alpha(
                geometry,
                local_x + 0.5 / rect_width,
                local_y + 0.5 / rect_height,
                rect_width,
                rect_height,
                feather_amount,
            );
            if feather > 0.0 {
                blend_pixel(
                    pixels,
                    width,
                    x as usize,
                    y as usize,
                    color,
                    opacity * feather,
                );
            }
        }
    }
}

fn paint_rect_outline(
    PixelSurface {
        pixels,
        width,
        height,
    }: PixelSurface<'_>,
    ShapeBounds {
        left,
        top,
        right,
        bottom,
    }: ShapeBounds,
    RectStroke {
        stroke_width,
        css,
        opacity,
        stroke_style,
        scale,
    }: RectStroke<'_>,
) {
    let color = parse_color(css).unwrap_or([255, 255, 255, 255]);
    let max_x = width as isize;
    let max_y = height as isize;
    let outside = stroke_width / 2;
    let outer_left = left - outside;
    let outer_top = top - outside;
    let outer_right = right + outside;
    let outer_bottom = bottom + outside;
    let rect_width = (right - left).max(1) as f32;
    let rect_height = (bottom - top).max(1) as f32;
    for y in outer_top.max(0)..outer_bottom.min(max_y) {
        for x in outer_left.max(0)..outer_right.min(max_x) {
            if x - outer_left >= stroke_width
                && outer_right - 1 - x >= stroke_width
                && y - outer_top >= stroke_width
                && outer_bottom - 1 - y >= stroke_width
            {
                continue;
            }
            let local_x = (x as f32 + 0.5 - left as f32).clamp(0.0, rect_width);
            let local_y = (y as f32 + 0.5 - top as f32).clamp(0.0, rect_height);
            let edges = [
                (local_y.abs(), local_x),
                ((rect_width - local_x).abs(), rect_width + local_y),
                (
                    (rect_height - local_y).abs(),
                    rect_width + rect_height + (rect_width - local_x),
                ),
                (
                    local_x.abs(),
                    2.0 * rect_width + rect_height + (rect_height - local_y),
                ),
            ];
            let path_distance = edges
                .into_iter()
                .min_by(|left, right| {
                    left.0
                        .partial_cmp(&right.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|edge| edge.1)
                .unwrap_or(0.0);
            if stroke_dash_visible_at(stroke_style, path_distance, stroke_width as f32, scale) {
                blend_pixel(pixels, width, x as usize, y as usize, color, opacity);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_layer_border(
    output: &mut RenderTarget,
    layer: &serde_json::Map<String, Value>,
    left: isize,
    top: isize,
    right: isize,
    bottom: isize,
    scale: f64,
    opacity: f32,
    geometry: &ShapeGeometry,
    feather_amount: ShapeFeather,
) -> bool {
    if layer
        .get("stroke")
        .and_then(Value::as_str)
        .is_none_or(|value| value.trim().is_empty())
        || layer.get("strokeEnabled").and_then(Value::as_bool) == Some(false)
    {
        return false;
    }
    let source_width = leading_number(layer.get("stroke")).unwrap_or(1.0).max(0.0);
    let stroke_width = (source_width * scale).round().max(1.0) as isize;
    let stroke_color = stroke_color(layer);
    if let ShapeGeometry::Path { points, closed } = geometry {
        paint_path_outline(
            output.pixels,
            output.width,
            output.height,
            left,
            top,
            right,
            bottom,
            points,
            *closed,
            layer.get("strokeCap").and_then(Value::as_str) == Some("flat"),
            stroke_width,
            stroke_color,
            opacity,
            layer.get("strokeStyle").and_then(Value::as_str),
            scale as f32,
            geometry,
            feather_amount,
        );
    } else if geometry.is_rectangle() && feather_amount.amount <= 0.0 {
        paint_rect_outline(
            PixelSurface {
                pixels: output.pixels,
                width: output.width,
                height: output.height,
            },
            ShapeBounds {
                left,
                top,
                right,
                bottom,
            },
            RectStroke {
                stroke_width,
                css: stroke_color,
                opacity,
                stroke_style: layer.get("strokeStyle").and_then(Value::as_str),
                scale: scale as f32,
            },
        );
    } else {
        paint_shape_outline(
            PixelSurface {
                pixels: output.pixels,
                width: output.width,
                height: output.height,
            },
            ShapeBounds {
                left,
                top,
                right,
                bottom,
            },
            ShapeStroke {
                stroke_width,
                color: stroke_color,
                opacity,
                geometry,
                stroke_style: layer.get("strokeStyle").and_then(Value::as_str),
                scale: scale as f32,
                feather_amount,
            },
        );
    }
    true
}

fn paint_shape_outline(
    PixelSurface {
        pixels,
        width,
        height,
    }: PixelSurface<'_>,
    ShapeBounds {
        left,
        top,
        right,
        bottom,
    }: ShapeBounds,
    ShapeStroke {
        stroke_width,
        color,
        opacity,
        geometry,
        stroke_style,
        scale,
        feather_amount,
    }: ShapeStroke<'_>,
) {
    let target_width = (right - left).max(1) as f32;
    let target_height = (bottom - top).max(1) as f32;
    let radius_x = stroke_width.max(1) as f32 / target_width;
    let radius_y = stroke_width.max(1) as f32 / target_height;
    let outset = feather_amount.outset(target_width, target_height);
    let start_x = (left - stroke_width / 2 - outset).max(0);
    let start_y = (top - stroke_width / 2 - outset).max(0);
    let end_x = (right + stroke_width / 2 + outset).min(width as isize);
    let end_y = (bottom + stroke_width / 2 + outset).min(height as isize);
    let color = parse_color(color).unwrap_or([255, 255, 255, 255]);
    for y in start_y..end_y {
        for x in start_x..end_x {
            let local_x = (x - left) as f32 / target_width;
            let local_y = (y - top) as f32 / target_height;
            if feather_amount.style == 0
                && !geometry.contains(local_x + 0.5 / target_width, local_y + 0.5 / target_height)
            {
                continue;
            }
            let edge = (feather_amount.style != 0
                && shape_edge_distance(geometry, local_x, local_y, target_width, target_height)
                    <= stroke_width as f32)
                || [
                    (-radius_x, 0.0),
                    (radius_x, 0.0),
                    (0.0, -radius_y),
                    (0.0, radius_y),
                    (-radius_x, -radius_y),
                    (radius_x, -radius_y),
                    (-radius_x, radius_y),
                    (radius_x, radius_y),
                ]
                .into_iter()
                .any(|(offset_x, offset_y)| {
                    !geometry.contains(
                        local_x + 0.5 / target_width + offset_x,
                        local_y + 0.5 / target_height + offset_y,
                    )
                });
            if !edge
                || !stroke_dash_visible(
                    stroke_style,
                    local_x,
                    local_y,
                    target_width,
                    target_height,
                    stroke_width as f32,
                    scale,
                )
            {
                continue;
            }
            blend_pixel(
                pixels,
                width,
                x as usize,
                y as usize,
                color,
                opacity
                    * shape_feather_alpha(
                        geometry,
                        local_x + 0.5 / target_width,
                        local_y + 0.5 / target_height,
                        target_width,
                        target_height,
                        feather_amount,
                    ),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_path_outline(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    left: isize,
    top: isize,
    right: isize,
    bottom: isize,
    points: &[(f32, f32)],
    closed: bool,
    flat_ends: bool,
    stroke_width: isize,
    color: &str,
    opacity: f32,
    stroke_style: Option<&str>,
    scale: f32,
    geometry: &ShapeGeometry,
    feather: ShapeFeather,
) {
    if points.len() < 2 || stroke_width <= 0 {
        return;
    }
    let target_width = (right - left).max(1) as f32;
    let target_height = (bottom - top).max(1) as f32;
    let target_points = points
        .iter()
        .map(|(x, y)| {
            (
                left as f32 + x * target_width,
                top as f32 + y * target_height,
            )
        })
        .collect::<Vec<_>>();
    let mut segments = target_points
        .windows(2)
        .map(|pair| (pair[0], pair[1]))
        .collect::<Vec<_>>();
    if closed {
        segments.push((target_points[target_points.len() - 1], target_points[0]));
    }
    let mut path_segments = Vec::with_capacity(segments.len());
    let mut path_offset = 0.0;
    for (start, end) in segments {
        let length = (end.0 - start.0).hypot(end.1 - start.1);
        if length <= f32::EPSILON {
            continue;
        }
        path_segments.push((start, end, length, path_offset));
        path_offset += length;
    }
    if path_segments.is_empty() {
        return;
    }

    let half_width = stroke_width as f32 / 2.0;
    let outset = feather.outset(target_width, target_height) as f32;
    let min_x = target_points
        .iter()
        .map(|point| point.0)
        .fold(f32::INFINITY, f32::min);
    let max_x = target_points
        .iter()
        .map(|point| point.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = target_points
        .iter()
        .map(|point| point.1)
        .fold(f32::INFINITY, f32::min);
    let max_y = target_points
        .iter()
        .map(|point| point.1)
        .fold(f32::NEG_INFINITY, f32::max);
    let start_x = (min_x - half_width - outset).floor().max(0.0) as usize;
    let end_x = (max_x + half_width + outset).ceil().min(width as f32) as usize;
    let start_y = (min_y - half_width - outset).floor().max(0.0) as usize;
    let end_y = (max_y + half_width + outset).ceil().min(height as f32) as usize;
    let color = parse_color(color).unwrap_or([255, 255, 255, 255]);

    for y in start_y..end_y {
        for x in start_x..end_x {
            let point = (x as f32 + 0.5, y as f32 + 0.5);
            let closest = path_segments
                .iter()
                .filter_map(|(start, end, length, offset)| {
                    let dx = end.0 - start.0;
                    let dy = end.1 - start.1;
                    let along =
                        ((point.0 - start.0) * dx + (point.1 - start.1) * dy) / (length * length);
                    let beyond = along < 0.0 && *offset <= 0.0
                        || along > 1.0 && offset + length >= path_offset;
                    if flat_ends && !closed && beyond {
                        return None;
                    }
                    let projection = along.clamp(0.0, 1.0);
                    let nearest = (start.0 + projection * dx, start.1 + projection * dy);
                    let distance = (point.0 - nearest.0).hypot(point.1 - nearest.1);
                    (distance <= half_width + outset)
                        .then_some((distance, offset + projection * length))
                })
                .min_by(|left, right| {
                    left.0
                        .partial_cmp(&right.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            let Some((distance, path_distance)) = closest else {
                continue;
            };
            if !stroke_dash_visible_at(stroke_style, path_distance, stroke_width as f32, scale) {
                continue;
            }
            let alpha = if closed {
                shape_feather_alpha(
                    geometry,
                    (point.0 - left as f32) / target_width,
                    (point.1 - top as f32) / target_height,
                    target_width,
                    target_height,
                    feather,
                )
            } else if feather.amount > 0.0 {
                let p = feather.amount / 100.0;
                let radius =
                    (target_width.min(target_height) * (0.29 + 0.17 * p) * p).max(f32::EPSILON);
                let shift = match feather.style {
                    1 => radius / 2.0,
                    2 => radius,
                    _ => 0.0,
                };
                let t = ((half_width - distance + shift) / radius).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            } else {
                1.0
            };
            blend_pixel(pixels, width, x, y, color, opacity * alpha);
        }
    }
}

fn stroke_dash_visible(
    stroke_style: Option<&str>,
    local_x: f32,
    local_y: f32,
    width: f32,
    height: f32,
    stroke_width: f32,
    scale: f32,
) -> bool {
    let perimeter = 2.0 * (width + height);
    let distance = if local_y <= 0.2 {
        local_x * width
    } else if local_x >= 0.8 {
        width + local_y * height
    } else if local_y >= 0.8 {
        width + height + (1.0 - local_x) * width
    } else {
        2.0 * width + height + (1.0 - local_y) * height
    };
    stroke_dash_visible_at(stroke_style, distance, stroke_width, scale) || perimeter <= 0.0
}

fn stroke_dash_visible_at(
    stroke_style: Option<&str>,
    distance: f32,
    stroke_width: f32,
    scale: f32,
) -> bool {
    let Some(style) = stroke_style else {
        return true;
    };
    let scale = scale.max(f32::EPSILON);
    let width = stroke_width.max(1.0);
    let (dash, gap) = match style.to_ascii_lowercase().as_str() {
        "square" => (width, (2.0 * scale).max(width * 2.0)),
        "short" => (
            (4.0 * scale).max(width * 3.0),
            (3.0 * scale).max(width * 2.0),
        ),
        "long" => (
            (10.0 * scale).max(width * 6.0),
            (6.0 * scale).max(width * 3.0),
        ),
        _ => return true,
    };
    (distance % (dash + gap)) < dash
}

/// [`blend_pixel`] at full opacity for a row whose destination is opaque, with the same rounding.
fn blend_row_over_opaque(destination: &mut [u8], source: &[u8]) {
    for (below, above) in destination
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(source.as_chunks::<4>().0)
    {
        let alpha = u16::from(above[3]);
        for channel in 0..3 {
            let sum =
                u16::from(above[channel]) * alpha + u16::from(below[channel]) * (255 - alpha) + 128;
            // Divides by 255, rounded to nearest; exact for every 8-bit input.
            below[channel] = ((sum + (sum >> 8)) >> 8) as u8;
        }
    }
}

pub(crate) fn blend_pixel(
    pixels: &mut [u8],
    width: usize,
    x: usize,
    y: usize,
    source: [u8; 4],
    opacity: f32,
) {
    let offset = (y * width + x) * 4;
    let source_alpha = source[3] as f32 / 255.0 * opacity.clamp(0.0, 1.0);
    if source_alpha >= 0.999 {
        pixels[offset..offset + 4].copy_from_slice(&source);
        return;
    }
    if source_alpha <= 0.0 {
        return;
    }
    let destination = &mut pixels[offset..offset + 4];
    let destination_alpha = destination[3] as f32 / 255.0;
    let result_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
    let mut values = [0.0; 4];
    for channel in 0..4 {
        let source_value = source[channel] as f32 * source_alpha;
        let destination_value =
            destination[channel] as f32 * destination_alpha * (1.0 - source_alpha);
        values[channel] = (source_value + destination_value) / result_alpha;
    }
    values[3] = result_alpha * 255.0;
    // The same result as `round() as u8`, in a form the compiler turns into SIMD: from 2^23 on an f32 has
    // no fraction, so adding it rounds ties to even and leaves the integer in the low bits.
    const WHOLE: f32 = 8_388_608.0;
    for (output, value) in destination.iter_mut().zip(values) {
        let even = (value + WHOLE) - WHOLE;
        let tie = if value - even >= 0.5 { 1.0 } else { 0.0 };
        *output = (even + tie + WHOLE).to_bits() as u8;
    }
}

fn paint_css_background(pixels: &mut [u8], width: usize, height: usize, css: &str) {
    if let Some((colors, angle)) = parse_linear_gradient(css) {
        let angle = angle.to_radians();
        let direction_x = angle.sin();
        let direction_y = -angle.cos();
        let max_x = width.saturating_sub(1).max(1) as f32;
        let max_y = height.saturating_sub(1).max(1) as f32;
        let span = max_x * direction_x.abs() + max_y * direction_y.abs();
        for y in 0..height {
            for x in 0..width {
                let coordinate = ((x as f32 - max_x * 0.5) * direction_x
                    + (y as f32 - max_y * 0.5) * direction_y)
                    / span;
                let color = positioned_gradient_color(&colors, (coordinate + 0.5).clamp(0.0, 1.0));
                let offset = (y * width + x) * 4;
                pixels[offset..offset + 4].copy_from_slice(&color);
            }
        }
        return;
    }

    let color = parse_color(css).unwrap_or([0, 0, 0, 255]);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&color);
    }
}

type LinearGradient = (Vec<(f32, [u8; 4])>, f32);

fn parse_linear_gradient(value: &str) -> Option<LinearGradient> {
    let value = value.trim();
    let prefix = "linear-gradient(";
    if !value.to_ascii_lowercase().starts_with(prefix) || !value.ends_with(')') {
        return None;
    }
    let arguments = split_css_arguments(&value[prefix.len()..value.len() - 1]);
    if arguments.len() < 2 {
        return None;
    }
    let parse_stop = |argument: &str| -> Option<([u8; 4], Option<f32>)> {
        if let Some(color) = parse_color(argument) {
            return Some((color, None));
        }
        let (color, position) = argument.trim().rsplit_once(char::is_whitespace)?;
        let position = position.strip_suffix('%')?.parse::<f32>().ok()? / 100.0;
        if !position.is_finite() || !(0.0..=1.0).contains(&position) {
            return None;
        }
        Some((parse_color(color.trim())?, Some(position)))
    };
    let (start, angle) = if parse_stop(&arguments[0]).is_some() {
        (0, 180.0)
    } else {
        (
            1,
            arguments[0]
                .trim()
                .strip_suffix("deg")
                .and_then(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(180.0),
        )
    };
    if !angle.is_finite() {
        return None;
    }
    let stops = arguments[start..]
        .iter()
        .map(|arg| parse_stop(arg))
        .collect::<Option<Vec<_>>>()?;
    if stops.len() < 2 {
        return None;
    }
    let explicit = stops[0].1.is_some();
    if stops.iter().any(|stop| stop.1.is_some() != explicit) {
        return None;
    }
    let count = stops.len();
    let stops = stops
        .into_iter()
        .enumerate()
        .map(|(i, (color, position))| (position.unwrap_or(i as f32 / (count - 1) as f32), color))
        .collect::<Vec<_>>();
    if stops.windows(2).any(|pair| pair[0].0 > pair[1].0) {
        return None;
    }
    Some((stops, angle))
}

fn positioned_gradient_color(stops: &[(f32, [u8; 4])], amount: f32) -> [u8; 4] {
    if amount < stops[0].0 {
        return stops[0].1;
    }
    let index = stops.partition_point(|stop| stop.0 <= amount);
    if index == stops.len() {
        return stops[stops.len() - 1].1;
    }
    let (left, right) = (stops[index - 1], stops[index]);
    blend_color(left.1, right.1, (amount - left.0) / (right.0 - left.0))
}

fn split_css_arguments(value: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut depth = 0_u32;
    let mut start = 0;
    for (index, character) in value.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                result.push(value[start..index].trim().to_string());
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    result.push(value[start..].trim().to_string());
    result
}

pub(crate) fn parse_color(value: &str) -> Option<[u8; 4]> {
    if !value.is_ascii() {
        return None;
    }
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    // PowerPoint files can name the system text and window colors instead of their values.
    if matches!(lower.as_str(), "black" | "#windowtext") {
        return Some([0, 0, 0, 255]);
    }
    if matches!(lower.as_str(), "white" | "#window") {
        return Some([255, 255, 255, 255]);
    }
    if lower == "transparent" {
        return Some([0, 0, 0, 0]);
    }
    if let Some(value) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|value| value.strip_suffix(')'))
    {
        let channels = split_css_arguments(value);
        if channels.len() == 3 || channels.len() == 4 {
            let red = channels[0].parse::<u8>().ok()?;
            let green = channels[1].parse::<u8>().ok()?;
            let blue = channels[2].parse::<u8>().ok()?;
            let alpha = if let Some(channel) = channels.get(3) {
                let value = channel
                    .parse::<f32>()
                    .ok()
                    .filter(|value| value.is_finite())?;
                (value.clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                255
            };
            return Some([blue, green, red, alpha]);
        }
    }
    let value = value.trim_start_matches('#');
    match value.len() {
        6 | 8 => {
            let red = u8::from_str_radix(&value[0..2], 16).ok()?;
            let green = u8::from_str_radix(&value[2..4], 16).ok()?;
            let blue = u8::from_str_radix(&value[4..6], 16).ok()?;
            let alpha = if value.len() == 8 {
                u8::from_str_radix(&value[6..8], 16).ok()?
            } else {
                255
            };
            Some([blue, green, red, alpha])
        }
        _ => None,
    }
}

fn blend_color(start: [u8; 4], end: [u8; 4], amount: f32) -> [u8; 4] {
    let amount = amount.clamp(0.0, 1.0);
    [
        (start[0] as f32 + (end[0] as f32 - start[0] as f32) * amount).round() as u8,
        (start[1] as f32 + (end[1] as f32 - start[1] as f32) * amount).round() as u8,
        (start[2] as f32 + (end[2] as f32 - start[2] as f32) * amount).round() as u8,
        (start[3] as f32 + (end[3] as f32 - start[3] as f32) * amount).round() as u8,
    ]
}

fn draw_text_layer(
    output: &mut RenderTarget,
    slide: &SceneSlide,
    layer: &SceneLayer,
    TextLayerOptions {
        fallback,
        linked_text_context,
        use_presentation_text,
        paint_box,
    }: TextLayerOptions<'_>,
    renderer: &mut NativeRenderRuntime,
    text_reveal_visual: Option<&native_object_builds::TextRevealVisual>,
) -> bool {
    let slide_width = slide.width;
    let slide_height = slide.height;
    let source = &layer.source;
    let bounds = source.get("bounds").and_then(Value::as_object);
    let x = bounds
        .and_then(|value| json_number(value.get("x")))
        .unwrap_or(slide_width * 0.14);
    let y = bounds
        .and_then(|value| json_number(value.get("y")))
        .unwrap_or(slide_height * 0.22);
    let bounds_width = bounds
        .and_then(|value| json_number(value.get("width")))
        .unwrap_or(slide_width * 0.72);
    let bounds_height = bounds
        .and_then(|value| json_number(value.get("height")))
        .unwrap_or(slide_height * 0.56);
    let mut style = merged_text_style(&slide.source, source);
    if let Some(color) = native_linked_text::resolve_countdown_timer_color(
        &style,
        linked_text_context,
        chrono::Local::now(),
    ) {
        style.insert("textColor".into(), json!(color));
    }
    if slide.source.get("ignoreBuilds").and_then(Value::as_bool) != Some(true) {
        if let Some(reveal) = text_reveal_visual {
            let children = reveal
                .child_opacities
                .iter()
                .map(|(index, opacity)| (index.to_string(), json!(opacity)))
                .collect();
            style.insert("_textRevealMode".into(), json!(reveal.mode.as_str()));
            style.insert(
                "_textRevealChildInitialVisible".into(),
                json!(reveal.initial_visible),
            );
            style.insert("_textRevealChildOpacities".into(), Value::Object(children));
            if let Some(index) = reveal.isolated_child {
                style.insert("_textRevealIsolatedChild".into(), json!(index));
            }
        } else if let Some(reveal) = source
            .get("textReveal")
            .filter(|value| matches!(value["mode"].as_str(), Some("paragraph" | "underline")))
        {
            let step = slide
                .source
                .get("buildStep")
                .and_then(Value::as_f64)
                .filter(|step| step.is_finite())
                .unwrap_or(0.0);
            let underline = reveal["mode"] == "underline";
            let origin = reveal.get("fromIndex").and_then(Value::as_u64).unwrap_or(0);
            let initial = if underline {
                origin.saturating_sub(1)
            } else {
                origin.max(1)
            };
            let visible = reveal["children"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|child| {
                    child["step"]
                        .as_f64()
                        .is_some_and(|child_step| child_step <= step)
                })
                .filter_map(|child| child["index"].as_u64())
                .max()
                .map_or(initial, |index| {
                    initial.max(index.saturating_add(if underline { 1 } else { 2 }))
                });
            style.insert("_textRevealMode".into(), reveal["mode"].clone());
            style.insert(
                if underline {
                    "_textRevealVisibleUnderlines"
                } else {
                    "_textRevealVisibleParagraphs"
                }
                .into(),
                json!(visible),
            );
        }
    }
    let ticker_elapsed = crate::native_ticker::apply_text_style(&mut style, linked_text_context);
    let font_size = json_number(style.get("fontSize")).unwrap_or(90.0).max(1.0);
    let color = style
        .get("textColor")
        .and_then(Value::as_str)
        .and_then(parse_color)
        .unwrap_or([255, 255, 255, 255]);
    let left = (x / slide_width * output.width as f64).round() as isize;
    let top = (y / slide_height * output.height as f64).round() as isize;
    let native_width = (bounds_width / slide_width * output.width as f64)
        .round()
        .max(1.0) as usize;
    let native_height = (bounds_height / slide_height * output.height as f64)
        .round()
        .max(1.0) as usize;
    let right = left + native_width as isize;
    let bottom = top + native_height as isize;
    let geometry = ShapeGeometry::from_layer(source, x, y, bounds_width, bounds_height);
    let opacity = json_number(source.get("opacity"))
        .unwrap_or(100.0)
        .clamp(0.0, 100.0) as f32
        / 100.0;
    let font_scale = output.height as f64 / slide_height;
    style.insert("_layerOpacity".to_string(), json!(opacity));
    style.insert("_fontScale".to_string(), json!(font_scale));
    if let Some(runs) = source.get("textRuns") {
        style.insert("_textRuns".to_string(), runs.clone());
    }
    let mut rendered = false;
    let cut_out = style
        .get("textFillMode")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode.eq_ignore_ascii_case("Text Cut Out"))
        .then(|| {
            CutOutBackdrop::capture(
                output.pixels,
                output.width,
                output.height,
                (left, top, right, bottom),
            )
        });

    let source_text = source
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let use_presentation_text = source
        .get("usePresentationText")
        .and_then(Value::as_bool)
        .unwrap_or(use_presentation_text);
    let base_text = if (use_presentation_text
        && (layer.kind == SceneLayerKind::Text
            || (layer.kind == SceneLayerKind::Shape && source_text.is_empty())))
        || (source_text.is_empty() && source.get("usePresentationText").is_none())
    {
        fallback
    } else {
        source_text
    };
    if style.get("preserveNotesFormat").and_then(Value::as_bool) == Some(true)
        && style.get("linkedTextEnabled").and_then(Value::as_bool) != Some(false)
    {
        let slide_key = match style.get("linkedTextSource").and_then(Value::as_str) {
            Some("Slide Notes") => Some("slide"),
            Some("Next Slide Notes") => Some("nextSlide"),
            _ => None,
        };
        if let Some(note_style) = slide_key
            .and_then(|key| linked_text_context.get(key))
            .and_then(|slide| slide.get("notesTextStyle"))
            .and_then(Value::as_object)
        {
            style.extend(note_style.clone());
        }
        if let Some(runs) = slide_key
            .and_then(|key| linked_text_context.get(key))
            .and_then(|slide| slide.get("notesRuns"))
        {
            style.insert("_textRuns".to_string(), runs.clone());
        }
    }
    let margin = |field: &str, limit: usize| -> usize {
        (json_number(style.get(field)).unwrap_or(0.0).max(0.0) * font_scale)
            .round()
            .min(limit as f64) as usize
    };
    let margin_left = margin("textMarginLeft", native_width);
    let margin_right = margin("textMarginRight", native_width);
    let margin_top = margin("textMarginTop", native_height);
    let margin_bottom = margin("textMarginBottom", native_height);
    let text_left = left + margin_left as isize;
    let text_top = top + margin_top as isize;
    let text_width = native_width
        .saturating_sub(margin_left)
        .saturating_sub(margin_right);
    let text_height = native_height
        .saturating_sub(margin_top)
        .saturating_sub(margin_bottom);
    let mut linked_text = resolve_linked_text(base_text, &style, linked_text_context);
    if style.get("preserveNotesFormat") == Some(&Value::Bool(true)) {
        crate::native_render::apply_note_case(&mut linked_text, &mut style);
    }
    if let Some(runs) = style.get("_textRuns").and_then(Value::as_array) {
        let original = runs
            .iter()
            .filter_map(|run| run.get("text").and_then(Value::as_str))
            .collect::<String>();
        if original == linked_text {
            let link = (style.get("linkedTextEnabled").and_then(Value::as_bool) != Some(false))
                .then(|| {
                    style
                        .get("linkedTextLineTransform")
                        .and_then(Value::as_str)
                        .unwrap_or("None")
                });
            if let Some(transformed) = native_linked_text::transform_text_runs(
                runs,
                link,
                style
                    .get("capitalization")
                    .and_then(Value::as_str)
                    .unwrap_or("None"),
                style
                    .get("lineTransform")
                    .and_then(Value::as_str)
                    .unwrap_or("None"),
                style.get("lineTransformDelimiter").and_then(Value::as_str),
            ) {
                style.insert("_textRuns".into(), Value::Array(transformed));
            }
        }
    }
    let linked_text = if style.get("linkedTextEnabled").and_then(Value::as_bool) != Some(false) {
        apply_line_transform(
            &linked_text,
            style
                .get("linkedTextLineTransform")
                .and_then(Value::as_str)
                .unwrap_or("None"),
            None,
        )
    } else {
        linked_text
    };
    let capitalized_text = apply_capitalization(
        &linked_text,
        style
            .get("capitalization")
            .and_then(Value::as_str)
            .unwrap_or("None"),
    );
    let text = apply_line_transform(
        &capitalized_text,
        style
            .get("lineTransform")
            .and_then(Value::as_str)
            .unwrap_or("None"),
        style.get("lineTransformDelimiter").and_then(Value::as_str),
    );
    let scrolling = style.get("scrollingEnabled").and_then(Value::as_bool) == Some(true);
    let caret_source =
        (renderer.captures_canvas_text(source) && base_text == linked_text).then_some(base_text);
    let line_mask = (paint_box
        && style.get("linesOnlyEnabled").and_then(Value::as_bool) == Some(true))
    .then(|| {
        let mut rects = renderer.text_line_mask_rects(
            &text,
            text_width,
            text_height,
            (font_size * font_scale).max(1.0) as f32,
            &style,
        );
        for (left, top, right, bottom) in &mut rects {
            *left += margin_left as isize;
            *right += margin_left as isize;
            *top += margin_top as isize;
            *bottom += margin_top as isize;
        }
        rects
    });
    if layer.kind == SceneLayerKind::Shape && line_mask.is_some() {
        rendered |= draw_shape_shadow(
            output,
            source,
            left,
            top,
            right,
            bottom,
            slide_height,
            opacity,
            &geometry,
            shape_feather_amount(source),
            line_mask.as_deref(),
        );
    }
    let fill_outset =
        shape_feather_amount(source).outset(native_width as f32, native_height as f32);
    let clip_left = (left - fill_outset).max(0).min(output.width as isize) as usize;
    let clip_top = (top - fill_outset).max(0).min(output.height as isize) as usize;
    let clip_right = (right + fill_outset).max(0).min(output.width as isize) as usize;
    let clip_bottom = (bottom + fill_outset).max(0).min(output.height as isize) as usize;
    let before_fill = line_mask.as_ref().map(|_| {
        let mut before =
            Vec::with_capacity((clip_right - clip_left) * (clip_bottom - clip_top) * 4);
        for row in clip_top..clip_bottom {
            before.extend_from_slice(
                &output.pixels
                    [(row * output.width + clip_left) * 4..(row * output.width + clip_right) * 4],
            );
        }
        before
    });

    if paint_box
        && (source.get("fill").is_some()
            || source
                .get("fillType")
                .and_then(Value::as_str)
                .is_some_and(|value| {
                    value.eq_ignore_ascii_case("gradient")
                        || value.eq_ignore_ascii_case("media")
                        || value == "background-effect"
                }))
    {
        if geometry.is_closed()
            && paint_shape_background_effect(
                output,
                source,
                left,
                top,
                right,
                bottom,
                opacity,
                &geometry,
                shape_feather_amount(source),
                font_scale,
            )
        {
            rendered = true;
        }
        let fill = shape_fill_css(source);
        if fill != "transparent" && geometry.is_closed() {
            paint_shape_css(
                PixelSurface {
                    pixels: output.pixels,
                    width: output.width,
                    height: output.height,
                },
                ShapeBounds {
                    left,
                    top,
                    right,
                    bottom,
                },
                ShapeFill {
                    css: &fill,
                    opacity,
                    geometry: &geometry,
                    feather_amount: shape_feather_amount(source),
                },
            );
            rendered = true;
        }
        if source
            .get("fillType")
            .and_then(Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case("media"))
            && draw_slide_media_in_bounds(
                output,
                source,
                left,
                top,
                right,
                bottom,
                renderer,
                Some(&geometry),
                (bounds_width, bounds_height),
                output.width as f64 / slide_width,
                output.height as f64 / slide_height,
                shape_feather_amount(source),
            )
        {
            rendered = true;
        }
    }

    if let (Some(rects), Some(before)) = (line_mask, before_fill) {
        for y in clip_top as isize..clip_bottom as isize {
            for x in clip_left as isize..clip_right as isize {
                if !rects.iter().any(|&(l, t, r, b)| {
                    x - left >= l && x - left < r && y - top >= t && y - top < b
                }) {
                    let index = (y as usize * output.width + x as usize) * 4;
                    let saved = ((y as usize - clip_top) * (clip_right - clip_left) + x as usize
                        - clip_left)
                        * 4;
                    output.pixels[index..index + 4].copy_from_slice(&before[saved..saved + 4]);
                }
            }
        }
    }

    if paint_box
        && draw_layer_border(
            output,
            source,
            left,
            top,
            right,
            bottom,
            output.height as f64 / slide_height,
            opacity,
            &geometry,
            shape_feather_amount(source),
        )
    {
        rendered = true;
    }

    let cleared_ticker = text.is_empty() && crate::native_ticker::is_enabled_ticker(&style);
    if text.is_empty() && caret_source.is_none() {
        // A cleared ticker owns empty text and must suppress the cue fallback.
        return rendered || cleared_ticker;
    }
    let media_fill_enabled = !text.is_empty()
        && style
            .get("textFillMode")
            .and_then(Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case("Media Fill"));
    let media_fill = if media_fill_enabled {
        text_media_fill_image(&style, renderer, output.width.max(output.height) as u32)
    } else {
        None
    };
    if media_fill_enabled && media_fill.is_none() && text_media_fill_has_source(&style) {
        output.dynamic_media = true;
    }
    if let Some(frame) = media_fill.as_ref() {
        output.dynamic_media |= frame.dynamic;
    }
    renderer.media_fill_moves = media_fill.as_ref().is_some_and(|frame| frame.dynamic);
    let media_fill_image = media_fill.as_ref().map(|frame| frame.image.as_ref());
    let text_color = [
        color[0],
        color[1],
        color[2],
        (color[3] as f32 * opacity).round() as u8,
    ];
    let text_font_size = (font_size * font_scale).max(1.0) as f32;
    renderer.cut_out_backdrop = cut_out;
    let text_rendered = if scrolling && !text.is_empty() {
        renderer.draw_scrolling_text_box_with_media(
            output.pixels,
            output.width,
            output.height,
            &text,
            text_left,
            text_top,
            text_width,
            text_height,
            text_font_size,
            text_color,
            &style,
            slide_width,
            ticker_elapsed.unwrap_or(output.scroll_elapsed_seconds),
            media_fill_image,
            caret_source,
        )
    } else {
        renderer.draw_text_box_with_media(
            output.pixels,
            output.width,
            output.height,
            &text,
            text_left,
            text_top,
            text_width,
            text_height,
            text_font_size,
            text_color,
            &style,
            media_fill_image,
            None,
            caret_source,
        )
    };
    renderer.cut_out_backdrop = None;
    if text_rendered {
        rendered = true;
    }
    rendered || cleared_ticker
}

fn text_media_fill_image(
    style: &serde_json::Map<String, Value>,
    renderer: &mut NativeRenderRuntime,
    output_side: u32,
) -> Option<NativeImageFrame> {
    let path = ["mediaFillSourcePath", "mediaFillUrl"]
        .into_iter()
        .filter_map(|key| style.get(key))
        .find_map(local_media_path)?;
    let media_type = style
        .get("mediaFillType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let extension_video = path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi"
            )
        });
    let mut playback_opacity = 1.0;
    let video = media_type.eq_ignore_ascii_case("video") || extension_video;
    let frame = if video {
        let frame = renderer
            .video_frame_with_clock(
                &path,
                style
                    .get("mediaFillPlaybackState")
                    .and_then(Value::as_object),
                VideoDecoding {
                    hardware_disabled: style.get("mediaHardwareDecoding").and_then(Value::as_str)
                        == Some("disabled"),
                    turned: false,
                },
            )
            .ok()
            .flatten()
            .map(|image| NativeImageFrame {
                image,
                dynamic: !renderer.static_images,
            });
        playback_opacity = native_fill_playback::opacity(renderer, &path, style, "mediaFill");
        frame
    } else if effects_animate(style.get("mediaFillEffects")) {
        renderer.image_frame_for_effects(&path, output_side).ok()
    } else {
        renderer.image_frame(&path).ok()
    };
    let frame = frame?;
    let photo = (!video).then_some(path.as_path());
    let (mut image, animated) =
        adjusted_object_media_image(&frame.image, style, "mediaFill", renderer, photo)?;
    if playback_opacity < 1.0 {
        let mut faded = image.to_rgba8();
        for pixel in faded.pixels_mut() {
            pixel[3] = (f64::from(pixel[3]) * playback_opacity).round() as u8;
        }
        image = Arc::new(DynamicImage::ImageRgba8(faded));
    }
    Some(NativeImageFrame {
        image,
        dynamic: frame.dynamic || (animated && !renderer.still),
    })
}

pub fn text_line_height(style: &serde_json::Map<String, Value>, font_size: f32) -> f32 {
    crate::native_text_layout::ParagraphStyle::from_style(style, 1.0).line_height(font_size)
}

fn merged_text_style(
    slide: &serde_json::Map<String, Value>,
    layer: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut style = slide
        .get("textStyle")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(layer_style) = layer.get("textStyle").and_then(Value::as_object) {
        style.extend(layer_style.clone());
    }
    style
}

fn draw_fallback_text(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    text: &str,
    renderer: &mut NativeRenderRuntime,
) {
    let mut style = serde_json::Map::new();
    style.insert("textHorizontalAlign".to_string(), json!("left"));
    style.insert("textVerticalAlign".to_string(), json!("bottom"));
    renderer.draw_text_box(
        pixels,
        width,
        height,
        text,
        (width as f64 * 0.025).round() as isize,
        0,
        (width as f64 * 0.95).round() as usize,
        (height as f64 * 0.96).round() as usize,
        (height as f64 * 0.06).max(12.0) as f32,
        [255, 255, 255, 255],
        &style,
    );
}

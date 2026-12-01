use std::{future::Future, sync::Arc};

use gpui::{div, prelude::*, App, Asset, AssetSource, Image, Pixels, SharedString, Window};
use orbit_ui::{controls::data_color, Assets, Translator};
use serde_json::Value;

pub const PRESETS: [(&str, &str, &str); 32] = [
    ("Zero", "0", "0"),
    ("One", "1", "1"),
    ("Two", "2", "2"),
    ("Three", "3", "3"),
    ("Four", "4", "4"),
    ("Five", "5", "5"),
    ("Six", "6", "6"),
    ("Seven", "7", "7"),
    ("Eight", "8", "8"),
    ("Nine", "9", "9"),
    ("All", "x", "XClear"),
    ("Megahorn", "speakerphone", "Megaphone"),
    ("Play", "player-play", "Play"),
    ("Bulb", "bulb", "Bulb"),
    ("Sunglasses", "clear-sunglasses", "Sunglasses"),
    ("Arrow", "arrow-right", "Arrow"),
    ("Target", "target", "Target"),
    ("Star", "star", "Star"),
    ("Sun", "clear-sun", "Sun"),
    ("Bell", "clear-bell", "Bell"),
    ("Paperclip", "clear-paperclip", "Paperclip"),
    ("Flask", "clear-flask", "Flask"),
    ("Eyeglasses", "clear-glasses", "Glasses"),
    ("Cupcake", "clear-cupcake", "Cupcake"),
    ("Slide", "notes", "Slide"),
    ("Hat", "clear-hat", "Hat"),
    ("Flower", "clear-flower", "Flower"),
    ("Heart", "clear-heart", "Heart"),
    ("Message", "clear-message", "Message"),
    ("Audio", "music", "Audio"),
    ("Cloud", "clear-cloud", "Cloud"),
    ("Exclamation", "clear-exclamation", "Exclamation"),
];

pub fn preset_label(label: &str, t: &Translator) -> String {
    if label.len() == 1 {
        label.to_owned()
    } else {
        t.t(&format!("automation.macros.icon.{label}"))
    }
}

pub fn title(group: &Value, t: &Translator) -> String {
    if group["id"] == orbit_host::clear_groups::BUILTIN_ID
        && group["title"] == "Clear All"
        && group["isClearAll"].is_null()
    {
        t.t("presentation.command.clearAll")
    } else {
        group["title"].as_str().unwrap_or("").to_owned()
    }
}

pub fn tint(group: &Value) -> Option<&str> {
    (group["iconTinted"] == true)
        .then_some(group["iconTint"].as_str())
        .flatten()
}

#[derive(Clone, Hash, Eq, PartialEq)]
struct CustomSource {
    data: SharedString,
    color: [u8; 4],
}

struct CustomIcon;

impl Asset for CustomIcon {
    type Source = CustomSource;
    type Output = Option<Arc<Image>>;

    fn load(
        source: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        cx.background_spawn(async move {
            let bytes =
                orbit_host::render_custom_clear_group_icon(&source.data, source.color).ok()?;
            Some(Arc::new(Image::from_bytes(gpui::ImageFormat::Png, bytes)))
        })
    }
}

#[derive(IntoElement)]
pub struct ClearIcon {
    glyph: String,
    custom: Option<CustomSource>,
    color: gpui::Rgba,
    size: Pixels,
}

impl ClearIcon {
    pub fn new(group: &Value, fallback: String, color: gpui::Rgba, size: Pixels) -> Self {
        let color = tint(group).map(data_color).unwrap_or(color);
        let kind = group["imageType"]
            .as_str()
            .and_then(|kind| kind.strip_prefix("ImageType"));
        let custom = if kind == Some("Custom") {
            group["imageData"].as_str().map(|data| CustomSource {
                data: data.to_owned().into(),
                color: [color.r, color.g, color.b, color.a]
                    .map(|channel| (channel * 255.).round() as u8),
            })
        } else {
            None
        };
        let glyph = PRESETS
            .iter()
            .find(|(name, _, _)| Some(*name) == kind)
            .map_or(fallback, |(_, icon, _)| (*icon).to_owned());
        Self {
            glyph,
            custom,
            color,
            size,
        }
    }
}

impl RenderOnce for ClearIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let content = if let Some(image) = self
            .custom
            .as_ref()
            .and_then(|source| window.use_asset::<CustomIcon>(source, cx))
            .flatten()
        {
            gpui::img(image).size(self.size).into_any_element()
        } else {
            gpui::svg()
                .data(knockout_svg(&self.glyph).as_bytes())
                .size(self.size)
                .text_color(self.color)
                .into_any_element()
        };
        div()
            .flex_none()
            .size(self.size)
            .flex()
            .items_center()
            .justify_center()
            .child(content)
    }
}

const DIGIT_PATHS: [&str; 10] = [
    "M8 9a4 4 0 0 1 8 0v6a4 4 0 0 1-8 0z",
    "M9 8l3-3v14m-3 0h6",
    "M8 9a4 4 0 0 1 8 0q0 2-2 4l-6 6h8",
    "M8 8a4 3 0 0 1 8 0q0 3-4 3 4 0 4 4a4 4 0 0 1-8 1",
    "M14 5l-7 9h10m-3-9v14",
    "M16 5H9l-1 6q8-2 8 4a4 4 0 0 1-8 1",
    "M16 7q-2-4-5-1-3 3-3 8a4 4 0 1 0 8 0q0-5-7-2",
    "M8 5h8l-6 14",
    "M12 5c-5 0-5 7 0 7s5-7 0-7zm0 7c-6 0-6 7 0 7s6-7 0-7z",
    "M8 17q2 4 5 1 3-3 3-8a4 4 0 1 0-8 0q0 5 7 2",
];

fn knockout_svg(glyph: &str) -> String {
    let cutout = match glyph.as_bytes() {
        [digit @ b'0'..=b'9'] => format!(
            "<path d='{}' fill='none' stroke='black' stroke-width='2.2' stroke-linecap='round' stroke-linejoin='round'/>",
            DIGIT_PATHS[(digit - b'0') as usize]
        ),
        _ if glyph == "circle" => String::new(),
        _ => Assets.load(&format!("icons/{glyph}.svg")).ok().flatten()
            .and_then(|bytes| std::str::from_utf8(&bytes).ok().map(|svg| {
                format!("<g transform='translate(4 4) scale(.667)' color='black'>{}</g>", svg.trim())
            })).unwrap_or_default(),
    };
    format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><defs><mask id='cutout'><rect width='24' height='24' fill='white'/>{cutout}</mask></defs><circle cx='12' cy='12' r='11.5' fill='white' mask='url(#cutout)'/></svg>"
    )
}

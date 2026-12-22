use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Studio {
    pub layers: Vec<Layer>,
    pub timer: Option<Timer>,
    pub folder: String,
    pub favorite: bool,
    pub light: Option<[f32; 2]>,
    pub subject: Option<[f32; 2]>,
    pub readability: f32,
    pub reflections_only: bool,
    pub reverse: bool,
    pub sensitivity: f32,
    pub audio_source: AudioSource,
    pub bass_only: bool,
    pub bpm: Option<u16>,
    pub caption: String,
    pub caption_height: f32,
    pub caption_size: f32,
    pub project: bool,
    pub project_slide: bool,
    pub end_only: bool,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            layers: Vec::new(),
            timer: None,
            folder: String::new(),
            favorite: false,
            light: None,
            subject: None,
            readability: 0.,
            reflections_only: false,
            reverse: false,
            sensitivity: 0.,
            audio_source: AudioSource::Program,
            bass_only: false,
            bpm: None,
            caption: String::new(),
            caption_height: 0.5,
            caption_size: 0.5,
            project: false,
            project_slide: false,
            end_only: false,
        }
    }
}
impl Studio {
    pub const MAX_LAYERS: usize = 8;
    pub fn sources(&self, media: &[serde_json::Value]) -> Vec<serde_json::Value> {
        self.layers
            .iter()
            .filter_map(|layer| layer.media_id.as_deref())
            .filter_map(|id| media.iter().find(|m| m["id"] == id))
            .map(|item| {
                serde_json::json!({
                    "id":item["id"],"sourcePath":item["sourcePath"],"type":item["type"]
                })
            })
            .collect()
    }
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
    pub(super) fn validate(&self) -> Result<(), String> {
        let unit = |v: f32| (0.0..=1.0).contains(&v);
        if self.layers.len() > Self::MAX_LAYERS
            || self.folder.chars().count() > 80
            || self.folder.contains(char::is_control)
            || !unit(self.readability)
            || !unit(self.sensitivity)
            || !self.audio_source.valid()
            || !unit(self.caption_size)
            || !unit(self.caption_height)
            || self.bpm.is_some_and(|v| !(30..=240).contains(&v))
            || self.caption.chars().count() > 250
            || self
                .light
                .iter()
                .chain(&self.subject)
                .flatten()
                .any(|v| !unit(*v))
            || self.timer.as_ref().is_some_and(|t| {
                !(1..=86400).contains(&t.seconds)
                    || t.source.as_ref().is_some_and(|s| s.trim().is_empty())
                    || t.end_macro.as_ref().is_some_and(|id| id.trim().is_empty())
                    || !unit(t.size)
                    || !unit(t.height)
            })
            || self.layers.iter().any(|l| {
                (l.kind == Overlay::Media) != l.media_id.is_some()
                    || (l.kind == Overlay::Media && l.speed < 0)
                    || l.media_id
                        .as_ref()
                        .is_some_and(|s| s.trim().is_empty() || s.len() > 256)
                    || !unit(l.opacity)
                    || !unit(l.size)
                    || !unit(l.x)
                    || !unit(l.y)
                    || !(-4..=4).contains(&l.speed)
                    || super::color_channels(&l.color).is_err()
            })
        {
            return Err("Invalid background layer, folder or timer settings.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum Overlay {
    Snow = 1,
    Dust,
    Confetti,
    Stars,
    Rain,
    Mist,
    Spotlight,
    Sparks,
    Bubbles,
    Beams,
    Shade,
    Halo,
    Flare,
    Stripes,
    Rays,
    Glitter,
    Baubles,
    StringLights,
    AudioRing,
    Equalizer,
    Waveform,
    PulseDots,
    Media,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum Blend {
    Normal,
    Add,
    Screen,
    Multiply,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Layer {
    pub kind: Overlay,
    pub media_id: Option<String>,
    pub color: String,
    pub opacity: f32,
    pub size: f32,
    pub speed: i8,
    pub x: f32,
    pub y: f32,
    pub visible: bool,
    pub locked: bool,
    pub blend: Blend,
}
impl Layer {
    pub fn new(kind: Overlay, color: String) -> Self {
        let festive = matches!(kind, Overlay::Baubles | Overlay::StringLights);
        Self {
            kind,
            media_id: None,
            color,
            opacity: if festive { 1.0 } else { 0.6 },
            size: 0.45,
            speed: 1,
            x: 0.5,
            y: if kind == Overlay::StringLights {
                0.1
            } else if festive {
                0.15
            } else {
                0.5
            },
            visible: true,
            locked: false,
            blend: Blend::Normal,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum Dial {
    Digits = 1,
    Ring,
    Line,
    Border,
    Analog,
    Candle,
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Timer {
    pub seconds: u32,
    pub source: Option<String>,
    pub dial: Dial,
    pub size: f32,
    pub height: f32,
    pub hide_at_end: bool,
    pub react: bool,
    pub count_up: bool,
    pub end_macro: Option<String>,
}
impl Default for Timer {
    fn default() -> Self {
        Self {
            seconds: 300,
            source: None,
            dial: Dial::Ring,
            size: 0.5,
            height: 0.5,
            hide_at_end: true,
            react: true,
            count_up: false,
            end_macro: None,
        }
    }
}

/// Blurs the alpha channel with two box passes per axis.
fn soften(pixels: &mut [u8], width: usize, height: usize, radius: usize) {
    for (count, length, step, stride) in
        [(height, width, 4, width * 4), (width, height, width * 4, 4)]
            .into_iter()
            .cycle()
            .take(4)
    {
        for start in (0..count).map(|line| line * stride + 3) {
            let line: Vec<u32> = (0..length)
                .map(|i| u32::from(pixels[start + i * step]))
                .collect();
            let mut sum: u32 = line.iter().take(radius).sum();
            for i in 0..length {
                sum += line.get(i + radius).copied().unwrap_or(0);
                if i > radius {
                    sum -= line[i - radius - 1];
                }
                pixels[start + i * step] = (sum / (2 * radius as u32 + 1)) as u8;
            }
        }
    }
}

pub(super) struct Caption {
    glyphs: Vec<(usize, u8)>,
    color: [u8; 3],
    project: bool,
    end_only: bool,
}
impl Caption {
    pub fn new(
        design: &super::Design,
        width: usize,
        height: usize,
    ) -> Result<Option<Self>, String> {
        let s = &design.studio;
        if s.caption.trim().is_empty() {
            return Ok(None);
        }
        let mut pixels = vec![0; width * height * 4];
        // The steep last term leaves everyday sizes alone and lets the top end fill the frame.
        let size = (height as f32
            * (0.035 + 0.095 * s.caption_size + 0.26 * s.caption_size.powi(6)))
        .max(1.);
        let top = (height as f32 * (s.caption_height - 0.5)) as isize;
        let mut style = serde_json::Map::new();
        style.insert("textVerticalAlign".into(), "middle".into());
        style.insert("textHorizontalAlign".into(), "center".into());
        crate::native_render::NativeRenderRuntime::new_static_preview().draw_text_box(
            &mut pixels,
            width,
            height,
            &s.caption,
            0,
            top,
            width,
            height,
            size,
            [255; 4],
            &style,
        );
        if s.project {
            soften(&mut pixels, width, height, (height / 150).max(1));
        }
        let glyphs = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter_map(|(i, c)| (c[3] > 0).then_some((i, c[3])))
            .collect();
        Ok(Some(Self {
            glyphs,
            color: super::color_channels(&design.light_color)?,
            project: s.project,
            end_only: s.end_only && s.timer.is_some(),
        }))
    }
    pub fn draw(&self, pixels: &mut [u8], phase: f32) {
        if self.end_only && phase < 1. {
            return;
        }
        for &(i, alpha) in &self.glyphs {
            let opacity = f32::from(alpha) / 255.;
            if let Some(pixel) = pixels.get_mut(i * 4..i * 4 + 3) {
                for (channel, tint) in pixel.iter_mut().zip(self.color) {
                    if self.project {
                        // Projected light brightens the surface, so its folds stay visible.
                        let lit = f32::from(*channel) * (1. + 1.7 * opacity)
                            + f32::from(tint) * opacity * 0.2;
                        *channel = lit.min(255.).round() as u8;
                        continue;
                    }
                    *channel = (f32::from(*channel) * (1. - opacity) + f32::from(tint) * opacity)
                        .round() as u8;
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum AudioSource {
    Program,
    Music,
    Track(String),
    Input(String),
}
impl AudioSource {
    pub fn valid(&self) -> bool {
        !matches!(self,Self::Input(id)|Self::Track(id) if id.trim().is_empty() || id.len()>256 || id.contains(char::is_control))
    }
}

use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

mod gpu;
mod media;
mod studio;
mod words;
pub use studio::*;
pub mod presets;
pub use gpu::warm_up;
pub use gpu::Renderer;

pub const LIBRARY_ID: &str = "orbit-content";
pub const SAVE_CANCELLED: &str = "Moving background save cancelled.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SaveRequest {
    pub id: Option<String>,
    pub title: String,
    pub design: Design,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub still_phase: Option<f32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Design {
    pub dark_color: String,
    pub light_color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid_colors: Option<[String; 3]>,
    #[serde(default, skip_serializing_if = "Studio::is_empty")]
    pub studio: Studio,
    pub speed: f32,
    pub intensity: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<Style>,
}

impl Default for Design {
    fn default() -> Self {
        Self {
            dark_color: "#080d28".into(),
            light_color: "#7252d1".into(),
            mid_colors: None,
            studio: Studio::default(),
            speed: 1.0,
            intensity: 0.65,
            style: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Look {
    #[default]
    Wave,
    Aurora,
    Ripple,
    Grid,
    Flow,
    Mesh,
    Rays,
    Lines,
    Bokeh,
    Smoke,
    Orb,
    Cross,
    Bands,
    Vortex,
    Sphere,
    Pools,
    Beams,
    Chrome,
    Horizon,
    Lava,
    Velvet,
    Candles,
    Bethlehem,
    Disco,
    Mountains,
    Ocean,
    Window,
    Silk,
    Galaxy,
    DanceFloor,
    Pines,
    Sunrise,
    Clouds,
    Cathedral,
    Fireworks,
    SnowVillage,
    /// No base picture: the layers make the whole background.
    Empty,
    Drape,
    FlareWall,
    Glow,
    Spots,
    Haze,
    Tubes,
    Pass,
    LensStreaks,
    Water,
    Ink,
    Marble,
    Flame,
    Molten,
    Cells,
    Contours,
    LavaRings,
    WaveLines,
    Ridges,
    Ring,
    Arches,
    LineGrid,
    Floor,
    Chevrons,
    Hex,
    TileWall,
    Facets,
    Bars,
    Stripes,
    DotScreen,
    Sunburst,
    Weave,
    Stained,
    Wheel,
    Spiral,
    Slats,
    Squares,
    Mandala,
    WordWall,
    Marquee,
    TitleWords,
    WordRing,
    WordVortex,
    StoryCrawl,
    VerseReveal,
    Typewriter,
    WordRain,
    Fireflies,
    LightStreaks,
    Warp,
    StarTravel,
    MilkyWay,
    Constellations,
    Nebula,
    ShootingStars,
    StarTrails,
    Leaves,
    Petals,
    Lanterns,
    Flock,
    SkyLight,
    BethlehemStar,
    AdventCandles,
    CandleRow,
    EmptyTomb,
    Palms,
    TonguesOfFire,
    Crown,
    TrinityKnot,
    Tracery,
    PulseRings,
    WaveField,
    Speaker,
}

impl Look {
    pub fn is_words(self) -> bool {
        matches!(
            self,
            Self::WordWall
                | Self::Marquee
                | Self::TitleWords
                | Self::WordRing
                | Self::WordVortex
                | Self::StoryCrawl
                | Self::VerseReveal
                | Self::Typewriter
                | Self::WordRain
        )
    }

    pub fn hears_sound(self) -> bool {
        matches!(self, Self::PulseRings | Self::WaveField | Self::Speaker)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Finish {
    #[default]
    None,
    Reeded,
    Halftone,
    Mosaic,
    Prism,
    Ripple,
    Blinds,
    Frosted,
    Bloom,
    Mirror,
    Panels,
    Kaleido,
    ShiftedTiles,
    Slices,
    Lines,
    Strips,
    Seams,
    ArchMask,
    Fade,
    Vignette,
    Posterize,
    Shine,
    Spotlight,
    Trails,
    RainGlass,
    HeatShimmer,
    ColorSplit,
    BorderGlow,
    OldFilm,
    ScanLines,
    LedWall,
    TwoColor,
    LightLeaks,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VideoFormat {
    #[default]
    Mp4,
    WebM,
}

impl VideoFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::WebM => "webm",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Quality {
    Standard,
    #[default]
    High,
    Master,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Effects {
    pub shape: f32,
    pub texture: f32,
    pub space: f32,
    pub space_size: f32,
    pub finish: Finish,
    pub finish_amount: f32,
    pub finish_size: f32,
    pub soften: f32,
    pub glow_size: f32,
    pub streak: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            shape: 0.5,
            texture: 0.5,
            space: 0.0,
            space_size: 0.5,
            finish: Finish::None,
            finish_amount: 0.6,
            finish_size: 0.35,
            soften: 0.0,
            glow_size: 0.5,
            streak: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Resolution {
    #[default]
    Hd,
    FullHd,
    Qhd,
    UltraHd,
    Portrait,
    Ultrawide,
    Custom {
        width: u32,
        height: u32,
    },
}

impl Resolution {
    pub fn supports((width, height): (u32, u32)) -> bool {
        (64..=7680).contains(&width)
            && (64..=4320).contains(&height)
            && width.is_multiple_of(2)
            && height.is_multiple_of(2)
    }

    /// Keep a preview inside a bounding box while retaining the output aspect ratio.
    pub fn preview_dimensions(self, max_side: u32) -> (u32, u32) {
        let (width, height) = self.dimensions();
        let longest = u64::from(width.max(height).max(1));
        let scaled = |side| (u64::from(side) * u64::from(max_side) / longest).max(1) as u32;
        (scaled(width), scaled(height))
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Hd => (1280, 720),
            Self::FullHd => (1920, 1080),
            Self::Qhd => (2560, 1440),
            Self::UltraHd => (3840, 2160),
            Self::Portrait => (1080, 1920),
            Self::Ultrawide => (3840, 1080),
            Self::Custom { width, height } => (width, height),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Style {
    pub look: Look,
    pub scale: f32,
    pub detail: f32,
    pub warp: f32,
    pub angle: f32,
    pub variation: f32,
    pub movement: f32,
    pub cycles: f32,
    pub loop_seconds: f32,
    pub softness: f32,
    pub glow: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vignette: f32,
    pub grain: f32,
    pub resolution: Resolution,
    pub fps: u8,
    #[serde(default)]
    pub effects: Effects,
    #[serde(default)]
    pub format: VideoFormat,
    #[serde(default)]
    pub quality: Quality,
    #[serde(default = "one_loop")]
    pub loops: u8,
}

fn one_loop() -> u8 {
    1
}

impl Default for Style {
    fn default() -> Self {
        Self {
            look: Look::Wave,
            scale: 1.0,
            detail: 1.0,
            warp: 0.45,
            angle: 0.0,
            variation: 0.0,
            movement: 1.0,
            cycles: 1.0,
            loop_seconds: 8.0,
            softness: 0.25,
            glow: 0.0,
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            vignette: 0.0,
            grain: 0.0,
            resolution: Resolution::Hd,
            fps: 30,
            effects: Effects::default(),
            format: VideoFormat::default(),
            quality: Quality::default(),
            loops: one_loop(),
        }
    }
}

impl Design {
    pub fn style(&self) -> Style {
        self.style.unwrap_or_else(|| Style {
            loop_seconds: 8.0 / self.speed,
            ..Style::default()
        })
    }

    /// The same background with its base look as the first layer and its finish as the first filter,
    /// so that every part has a place in the order. The angle of the design moves to its scenes,
    /// where the operator sees it and where it leaves together with the scene.
    pub fn chained(mut self) -> Self {
        let mut style = self.style();
        let look = std::mem::replace(&mut style.look, Look::Empty);
        if look != Look::Empty {
            let mut layer = Layer::scene(look);
            layer.blend = Blend::Normal;
            layer.shape = style.effects.shape;
            layer.texture = style.effects.texture;
            self.studio.layers.insert(0, layer);
        }
        let angle = std::mem::take(&mut style.angle);
        for layer in &mut self.studio.layers {
            if layer.kind == Overlay::Scene {
                layer.rotation = (layer.rotation + angle + 180.).rem_euclid(360.) - 180.;
            }
        }
        let finish = std::mem::take(&mut style.effects.finish);
        if finish != Finish::None {
            let filter = Filter {
                kind: finish,
                amount: style.effects.finish_amount,
                size: style.effects.finish_size,
                visible: true,
            };
            self.studio.filters.insert(0, filter);
        }
        self.style = Some(style);
        self
    }

    pub fn preset(look: Look) -> Self {
        let (colors, warp, angle) = match look {
            Look::Wave => (
                ["#05061a", "#1a1a5e", "#5b3fd0", "#c46cf0", "#ffe3f6"],
                0.45,
                -6.0,
            ),
            Look::Aurora => (
                ["#020912", "#0b2a4a", "#3a4fb0", "#3fe0a8", "#d6fff0"],
                0.7,
                0.0,
            ),
            Look::Ripple => (
                ["#040a18", "#12315a", "#3f6fa8", "#f0a884", "#fff0de"],
                0.3,
                0.0,
            ),
            Look::Grid => (
                ["#03060f", "#0c2050", "#1f62c8", "#58c8f0", "#e6fbff"],
                0.15,
                0.0,
            ),
            _ => (
                ["#090f25", "#273b53", "#466781", "#6493b0", "#82bfdf"],
                0.4,
                0.0,
            ),
        };
        let [dark, low, mid, high, light] = colors.map(String::from);
        Self {
            dark_color: dark,
            light_color: light,
            mid_colors: Some([low, mid, high]),
            intensity: 0.85,
            style: Some(Style {
                look,
                warp,
                angle,
                loop_seconds: 12.0,
                ..Style::default()
            }),
            ..Self::default()
        }
    }
}

fn color_channels(color: &str) -> Result<[u8; 3], String> {
    let hex = color
        .strip_prefix('#')
        .filter(|text| text.len() == 6 && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("Background colors must use #RRGGBB.")?;
    let value = u32::from_str_radix(hex, 16).map_err(|error| error.to_string())?;
    Ok([value as u8, (value >> 8) as u8, (value >> 16) as u8])
}

fn validate_design(design: &Design) -> Result<(), String> {
    let style = design.style();
    design.studio.validate()?;
    let fx = style.effects;

    if !(0.5..=2.0).contains(&design.speed)
        || !(0.0..=2.0).contains(&design.intensity)
        || [
            (style.scale, 0.4, 3.0),
            (style.detail, 1.0, 6.0),
            (style.warp, 0.0, 1.5),
            (style.angle, -180.0, 180.0),
            (style.variation, 0.0, 50.0),
            (style.movement, 0.0, 1.5),
            (style.cycles, 1.0, 4.0),
            (style.loop_seconds, 4.0, 30.0),
            (style.softness, 0.0, 1.0),
            (style.glow, 0.0, 1.0),
            (style.brightness, 0.3, 1.8),
            (style.contrast, 0.5, 1.6),
            (style.saturation, 0.0, 1.6),
            (style.vignette, 0.0, 1.0),
            (style.grain, 0.0, 1.0),
        ]
        .into_iter()
        .any(|(value, min, max)| !(min..=max).contains(&value))
        || [
            fx.shape,
            fx.texture,
            fx.space,
            fx.space_size,
            fx.finish_amount,
            fx.finish_size,
            fx.soften,
            fx.glow_size,
            fx.streak,
        ]
        .iter()
        .any(|value| !(0.0..=1.0).contains(value))
        || !Resolution::supports(style.resolution.dimensions())
        || !matches!(style.loops, 1 | 2 | 3 | 6)
        || style.cycles.fract() != 0.0
        || !matches!(style.fps, 24 | 30 | 60)
    {
        return Err("Moving background settings are out of range.".into());
    }
    Ok(())
}

fn rgba_frame(
    renderer: &Renderer,
    (width, height): (u32, u32),
    phase: f32,
) -> Result<RgbaImage, String> {
    let mut pixels = vec![0; width as usize * height as usize * 4];
    renderer.paint(phase, &mut pixels)?;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    RgbaImage::from_raw(width, height, pixels).ok_or("Invalid background frame dimensions.".into())
}

pub(crate) fn save_image(
    design: &Design,
    media: &[Value],
    path: &Path,
    phase: Option<f32>,
) -> Result<(), String> {
    let resolution = design.style().resolution;
    let size = if phase.is_some() {
        resolution.dimensions()
    } else {
        resolution.preview_dimensions(480)
    };
    let renderer = Renderer::with_media(design, size.0, size.1, media, true)?;
    rgba_frame(&renderer, size, phase.unwrap_or(0.0))?
        .save(path)
        .map_err(|error| error.to_string())
}

struct LiveFrame {
    design: Value,
    renderer: Renderer,
    /// The size at which the renderer draws.
    shader: (u32, u32),
    outputs: Vec<LiveOutput>,
    loop_seconds: f64,
    timer_duration: Option<f32>,
    start: f64,
    last_used: f64,
    selection: Value,
    /// New pictures per second. The output timer runs at 30 and drifts past equal ticks, which repeats
    /// pictures, so a design that follows sound changes twice as often.
    rate: f64,
    tick: Option<u64>,
    /// How old a picture may be when an output of another size starts to show it.
    max_age: f64,
    phase: f32,
    drawn: u64,
    drawn_at: f64,
}

/// The pictures of a design at one size.
struct LiveOutput {
    scale: String,
    size: (u32, u32),
    placed: bool,
    view: gpu::View,
    picture: Arc<image::DynamicImage>,
    /// The drawing that `picture` shows.
    shown: Option<u64>,
    last_used: f64,
}

/// The designs that all outputs of this process show, so that each is drawn by one renderer.
static LIVE_FRAMES: Mutex<VecDeque<LiveFrame>> = Mutex::new(VecDeque::new());

pub(crate) struct LiveImage {
    /// Opaque RGBA for the compositor to process, or BGRA in output order when it is placed.
    pub picture: Arc<image::DynamicImage>,
    /// Already scaled for the output: it only needs centering.
    pub placed: bool,
}

/// The size of a design scaled into the output. `None` leaves the placement to the compositor.
fn placed_size(
    resolution: Resolution,
    scale: &str,
    (width, height): (u32, u32),
) -> Option<(u32, u32)> {
    let (design_width, design_height) = resolution.dimensions();
    let x = f64::from(width) / f64::from(design_width);
    let y = f64::from(height) / f64::from(design_height);
    let ratio = if scale.eq_ignore_ascii_case("fill") {
        x.max(y)
    } else {
        x.min(y)
    };
    let scaled = |side: u32| (f64::from(side) * ratio).round().max(1.0) as u32;
    let size = (scaled(design_width), scaled(design_height));
    if scale.eq_ignore_ascii_case("blur")
        || (scale.eq_ignore_ascii_case("stretch") && size != (width, height))
    {
        return None;
    }
    // A landscape design that fills a portrait output is 3.2 times its size. The graphics card scales that
    // far faster than the compositor, which needs hundreds of milliseconds per picture.
    (size.0.max(size.1) <= 8192
        && u64::from(size.0) * u64::from(size.1) <= 4 * u64::from(width) * u64::from(height))
    .then_some(size)
}

fn live_clock() -> f64 {
    static CLOCK: OnceLock<Instant> = OnceLock::new();
    CLOCK.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Frees designs that left the screen. A running timer keeps its start time while it is hidden.
pub(crate) fn release_unused() {
    let mut cache = LIVE_FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if cache.is_empty() {
        return;
    }
    let now = live_clock();
    let before = cache.len();
    let mut unused = false;
    cache.retain_mut(|frame| {
        let outputs = frame.outputs.len();
        frame.outputs.retain(|output| now - output.last_used < 1.0);
        unused |= frame.outputs.len() != outputs;
        frame.timer_duration.is_some() || now - frame.last_used < 1.0
    });
    if unused || cache.len() != before {
        gpu::reclaim();
    }
}

pub(crate) fn live_shader_ready() -> bool {
    warm_up();
    gpu::ready()
}

/// `output` is the scale mode and size to draw at, or `None` when the compositor still has to
/// process the picture at the design size.
pub(crate) fn live_frame(
    design: &Value,
    timer_seconds: Option<f32>,
    selection: &Value,
    output: Option<(&str, (u32, u32))>,
) -> Result<LiveImage, String> {
    let mut cache = LIVE_FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let elapsed = live_clock();
    let (scale, size) = output.unwrap_or_default();
    let known = cache.iter().position(|frame| {
        frame.design == *design
            && frame.selection == *selection
            && frame
                .outputs
                .iter()
                .any(|output| output.is_for(scale, size))
    });
    let index = match known {
        Some(index) => index,
        None => add_output(&mut cache, design, selection, elapsed, (scale, size))?,
    };
    let mut frame = cache
        .remove(index)
        .ok_or("The moving background cache entry disappeared.")?;
    let result = frame.picture(scale, size, elapsed, timer_seconds);
    cache.push_front(frame);
    // A background transition renders two designs together.
    cache.truncate(16);
    result
}

/// Lets an output share the renderer of outputs with other sizes, or starts one. Returns its place.
fn add_output(
    cache: &mut VecDeque<LiveFrame>,
    design: &Value,
    selection: &Value,
    elapsed: f64,
    (scale, output): (&str, (u32, u32)),
) -> Result<usize, String> {
    const LONGEST_SHADER_SIDE: u32 = 1920;
    let mut input = design.clone();
    let media = input.as_object_mut().and_then(|d| d.remove("sources"));
    let settings: Design = serde_json::from_value(input)
        .map_err(|error| format!("Invalid live background: {error}"))?;
    let style = settings.style();
    let placed = (output != (0, 0))
        .then(|| placed_size(style.resolution, scale, output))
        .flatten();
    let largest = style.resolution.preview_dimensions(LONGEST_SHADER_SIDE);
    let size = placed.unwrap_or(largest);
    let shader = if size.0.max(size.1) <= LONGEST_SHADER_SIDE {
        size
    } else {
        largest
    };
    let same = |frame: &LiveFrame| frame.design == *design && frame.selection == *selection;
    let index = match cache
        .iter()
        .position(|frame| same(frame) && frame.shader == shader)
    {
        Some(index) => index,
        None => {
            let media = media.as_ref().and_then(Value::as_array);
            let renderer =
                Renderer::without_view(&settings, shader, media.map_or(&[], Vec::as_slice), false)?;
            let follows_sound = settings.studio.sensitivity > 0.;
            let timer = settings.studio.timer.as_ref();
            let frame = LiveFrame {
                design: design.clone(),
                renderer,
                shader,
                outputs: Vec::new(),
                loop_seconds: f64::from(style.loop_seconds),
                timer_duration: timer.map(|timer| timer.seconds as f32),
                // Outputs of another size show the same run of the timer.
                start: cache
                    .iter()
                    .find(|frame| same(frame))
                    .map_or(elapsed, |frame| frame.start),
                last_used: elapsed,
                selection: selection.clone(),
                rate: if follows_sound { 60.0 } else { 30.0 },
                tick: None,
                max_age: if follows_sound { 0.02 } else { 0.1 },
                phase: 0.,
                drawn: 0,
                drawn_at: elapsed,
            };
            cache.push_front(frame);
            0
        }
    };
    let frame = &mut cache[index];
    let visible = placed.map_or(size, |_| (size.0.min(output.0), size.1.min(output.1)));
    let view = frame.renderer.view(&settings, size, visible)?;
    let (width, height) = view.size();
    frame.outputs.push(LiveOutput {
        scale: scale.to_owned(),
        size: output,
        placed: placed.is_some(),
        view,
        picture: Arc::new(image::DynamicImage::new_rgba8(width, height)),
        shown: None,
        last_used: elapsed,
    });
    Ok(index)
}

impl LiveOutput {
    fn is_for(&self, scale: &str, size: (u32, u32)) -> bool {
        self.scale == scale && self.size == size
    }
}

impl LiveFrame {
    fn picture(
        &mut self,
        scale: &str,
        size: (u32, u32),
        elapsed: f64,
        timer_seconds: Option<f32>,
    ) -> Result<LiveImage, String> {
        let output = self
            .outputs
            .iter_mut()
            .find(|output| output.is_for(scale, size))
            .ok_or("The moving background output disappeared.")?;
        self.last_used = elapsed;
        output.last_used = elapsed;
        let tick = (elapsed * self.rate) as u64;
        let unseen = self.drawn > 0
            && output.shown != Some(self.drawn)
            && elapsed - self.drawn_at < self.max_age;
        if self.tick != Some(tick) && !unseen {
            self.phase = match self.timer_duration {
                Some(duration) => timer_seconds.map_or_else(
                    || (elapsed - self.start) as f32 / duration,
                    |remaining| 1.0 - remaining / duration,
                ),
                None => ((tick as f64 / self.rate) / self.loop_seconds).fract() as f32,
            };
            self.renderer.draw_live(self.phase)?;
            self.drawn += 1;
            self.drawn_at = elapsed;
            self.tick = Some(tick);
        }
        if output.shown != Some(self.drawn) {
            if Arc::get_mut(&mut output.picture).is_none() {
                // A transition still shows the previous picture.
                let (width, height) = output.view.size();
                output.picture = Arc::new(image::DynamicImage::new_rgba8(width, height));
            }
            let pixels = Arc::get_mut(&mut output.picture)
                .and_then(image::DynamicImage::as_mut_rgba8)
                .ok_or("The moving background picture is in use.")?;
            self.renderer.read(&output.view, self.phase, pixels)?;
            if !output.placed {
                let row_bytes = output.view.size().0 as usize * 4;
                crate::native_media_effects::for_each_row(pixels, row_bytes, |_, row| {
                    for pixel in row.as_chunks_mut::<4>().0 {
                        pixel.swap(0, 2);
                    }
                });
            }
            output.shown = Some(self.drawn);
        }
        Ok(LiveImage {
            picture: Arc::clone(&output.picture),
            placed: output.placed,
        })
    }
}

fn webm_encoder() -> Option<&'static Path> {
    static ENCODER: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    ENCODER
        .get_or_init(|| {
            let local = ffmpeg_sidecar::paths::ffmpeg_path();
            let executable = if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            };
            let path = std::env::var_os("PATH").unwrap_or_default();
            std::iter::once(local)
                .chain(std::env::split_paths(&path).map(|dir| dir.join(executable)))
                .find(|path| {
                    let mut command = Command::new(path);
                    command
                        .args(["-hide_banner", "-encoders"])
                        .stdin(Stdio::null());
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        command.creation_flags(0x0800_0000);
                    }
                    command.output().is_ok_and(|output| {
                        output.status.success()
                            && String::from_utf8_lossy(&output.stdout)
                                .lines()
                                .any(|line| line.split_whitespace().nth(1) == Some("libvpx-vp9"))
                    })
                })
        })
        .as_deref()
}

pub fn supports_webm() -> bool {
    webm_encoder().is_some()
}

pub(crate) fn encode(
    design: &Design,
    media: &[Value],
    path: &Path,
    progress: impl Fn(u8) -> bool,
) -> Result<(), String> {
    let style = design.style();
    let (width, height) = style.resolution.dimensions();
    let renderer = Renderer::with_media(design, width, height, media, true)?;
    let fps = style.fps;
    let loop_frames = (style.loop_seconds * f32::from(fps)).round() as usize;
    let frames = design.studio.timer.as_ref().map_or_else(
        || loop_frames * usize::from(style.loops),
        |timer| timer.seconds as usize * usize::from(fps),
    );
    let executable = match style.format {
        VideoFormat::Mp4 => ffmpeg_sidecar::paths::ffmpeg_path(),
        VideoFormat::WebM => webm_encoder()
            .ok_or("WebM export requires FFmpeg with the libvpx-vp9 encoder.")?
            .to_owned(),
    };
    let mut command = Command::new(executable);
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-f",
            "rawvideo",
        ])
        .args([
            "-pixel_format",
            "bgra",
            "-video_size",
            &format!("{width}x{height}"),
            "-framerate",
            &fps.to_string(),
        ])
        .args(["-i", "pipe:0", "-pix_fmt", "yuv420p"]);
    match style.format {
        VideoFormat::Mp4 => {
            let crf = match style.quality {
                Quality::Standard => "23",
                Quality::High => "17",
                Quality::Master => "12",
            };
            command.args([
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-tune",
                "zerolatency",
                "-crf",
                crf,
                "-movflags",
                "+faststart",
            ]);
        }
        VideoFormat::WebM => {
            let crf = match style.quality {
                Quality::Standard => "35",
                Quality::High => "27",
                Quality::Master => "19",
            };
            command.args([
                "-c:v",
                "libvpx-vp9",
                "-lag-in-frames",
                "0",
                "-crf",
                crf,
                "-b:v",
                "0",
                "-deadline",
                "good",
                "-cpu-used",
                "4",
                "-row-mt",
                "1",
            ]);
        }
    }
    command
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("The background encoder could not start: {error}"))?;
    let mut cancelled = false;
    let write = (|| {
        let mut input = BufWriter::new(child.stdin.take().ok_or("The encoder has no input.")?);
        let mut pixels = vec![0; width as usize * height as usize * 4];
        for index in 0..frames {
            renderer.paint(
                if design.studio.timer.is_some() {
                    if index + 1 == frames {
                        1.0
                    } else {
                        index as f32 / frames as f32
                    }
                } else {
                    (index % loop_frames) as f32 / loop_frames as f32
                },
                &mut pixels,
            )?;
            input
                .write_all(&pixels)
                .map_err(|error| error.to_string())?;
            if !progress(((index + 1) * 99 / frames) as u8) {
                cancelled = true;
                return Ok(());
            }
        }
        input.flush().map_err(|error| error.to_string())
    })();
    if cancelled {
        let _ = child.kill();
        let _ = child.wait_with_output();
        return Err(SAVE_CANCELLED.into());
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "The background encoder failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    write
}

pub fn is_native_design(item: &Value) -> bool {
    item["motionBackground"].is_object() && item["motionBackground"].get("engine").is_none()
}

pub fn media_decoding_mode(item: &Value) -> Option<&str> {
    item["mediaHardwareDecoding"]
        .as_str()
        .or_else(|| (item["type"] == "video" && is_native_design(item)).then_some("disabled"))
}

pub(crate) fn media_patch(
    workspace: &Value,
    id: Option<&str>,
    title: &str,
    design: &Value,
    live: bool,
    still: bool,
    source: &Path,
) -> Result<(Value, String), String> {
    let timed = design["studio"]["timer"].is_object();
    let media_type = if live || still { "image" } else { "video" };
    let mut media = workspace["media"]
        .as_array()
        .cloned()
        .ok_or("Workspace media must be an array.")?;
    let mut libraries = workspace["mediaLibraries"]
        .as_array()
        .cloned()
        .ok_or("Workspace media libraries must be an array.")?;
    let id = if let Some(id) = id {
        let item = media
            .iter_mut()
            .find(|item| item["id"] == id && is_native_design(item))
            .ok_or("This moving background no longer exists.")?;
        item["title"] = json!(title);
        item["type"] = json!(media_type);
        item["motionBackgroundLive"] = json!(live);
        item["sourcePath"] = json!(source);
        if timed || item["motionBackground"]["studio"]["timer"].is_object() {
            item["backgroundPlayback"] = json!(if timed { "stop" } else { "loop" });
        }
        item["motionBackground"] = json!(design);
        id.to_owned()
    } else {
        match libraries.iter().find(|library| library["id"] == LIBRARY_ID) {
            Some(library)
                if library["type"] != "playlist" || library["mediaType"] != "graphics" =>
            {
                return Err("Orbit Content requires a graphics playlist.".into());
            }
            None => libraries.push(json!({
                "id": LIBRARY_ID, "title": "Orbit Content", "type": "playlist",
                "mediaType": "graphics", "itemFiles": []
            })),
            Some(_) => {}
        }
        let id = uuid::Uuid::new_v4().to_string();
        media.push(json!({
            "id": id, "title": title, "type": media_type, "libraryId": LIBRARY_ID,
            "motionBackgroundLive": live,
            "sourcePath": source, "motionBackground": design, "backgroundPlayback": if timed {"stop"}else{"loop"},
            "backgroundBehavior": "background", "backgroundScale": "fill"
        }));
        id
    };
    Ok((json!({"media": media, "mediaLibraries": libraries}), id))
}

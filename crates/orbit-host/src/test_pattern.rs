use crate::native_render::NativeRenderRuntime;
use image::{imageops::FilterType, DynamicImage, GenericImageView};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::Path, sync::OnceLock, time::Instant};

#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
enum Pattern {
    #[serde(rename = "blend-grid", rename_all = "camelCase")]
    Grid {
        spacing: usize,
        center_circle: bool,
        center_lines: bool,
        inverted: bool,
        #[serde(default = "enabled")]
        grid: bool,
    },
    #[serde(rename = "color-bars")]
    Bars {},
    #[serde(rename = "focus")]
    Focus {
        #[serde(default)]
        grid: bool,
        #[serde(default = "default_spacing")]
        spacing: usize,
    },
    #[serde(rename = "gray-scale")]
    Grayscale {},
    #[serde(rename = "black")]
    Black { level: f64 },
    #[serde(rename = "white")]
    White { level: f64 },
    #[serde(rename = "custom")]
    Custom { color: String },
    #[serde(rename = "lines")]
    Lines {
        color: String,
        background: String,
        speed: f64,
    },
    #[serde(rename = "radar")]
    Radar {
        color: String,
        background: String,
        grid: bool,
        spacing: usize,
        speed: f64,
    },
    #[serde(rename = "logo-bounce")]
    LogoBounce { speed: f64 },
    #[serde(rename = "text")]
    Text { text: String, font: String },
    #[serde(rename = "audio-video-sync")]
    AudioVideoSync { labels: Option<[String; 2]> },
}

/// Options ProPresenter applies on top of every pattern.
struct Overlay {
    motion: Option<(i64, f64)>,
    identify: bool,
    logo: Option<String>,
}

fn enabled() -> bool {
    true
}

fn default_spacing() -> usize {
    40
}

fn parse(value: &Value) -> Result<(Pattern, Overlay), String> {
    let mut pattern = value
        .as_object()
        .cloned()
        .ok_or("Invalid test pattern: expected an object.")?;
    let motion = pattern
        .remove("motion")
        .map(serde_json::from_value::<(i64, f64)>)
        .transpose()
        .map_err(|error| error.to_string())?;
    let identify = match pattern.remove("identify") {
        None => false,
        Some(Value::Bool(value)) => value,
        Some(_) => return Err("Test pattern identify must be a boolean.".into()),
    };
    let logo = match pattern.remove("logo") {
        None => None,
        Some(Value::String(value)) if value == "orbit" => Some(value),
        Some(Value::String(value)) if Path::new(&value).is_absolute() => Some(value),
        Some(_) => {
            return Err("Test pattern logo must be \"orbit\" or an absolute image path.".into())
        }
    };
    let pattern: Pattern = serde_json::from_value(Value::Object(pattern))
        .map_err(|error| format!("Invalid test pattern: {error}"))?;
    let speed = |speed: &f64| speed.is_finite() && (0.0..=100.0).contains(speed);
    let spacing = |spacing: &usize| (2..=4096).contains(spacing);
    match &pattern {
        Pattern::Grid { spacing: value, .. }
        | Pattern::Focus { spacing: value, .. }
        | Pattern::Radar { spacing: value, .. }
            if !spacing(value) =>
        {
            return Err("Test pattern grid spacing must be between 2 and 4096 pixels.".into())
        }
        Pattern::Black { level } if !level.is_finite() || !(0.0..=50.0).contains(level) => {
            return Err("Black test pattern level must be between 0 and 50.".into())
        }
        Pattern::White { level } if !level.is_finite() || !(50.0..=100.0).contains(level) => {
            return Err("White test pattern level must be between 50 and 100.".into())
        }
        Pattern::Custom { color } if rgb(color).is_none() => {
            return Err("Custom test pattern requires a six-digit hex color.".into())
        }
        Pattern::Lines {
            color, background, ..
        }
        | Pattern::Radar {
            color, background, ..
        } if rgb(color).is_none() || rgb(background).is_none() => {
            return Err("Test pattern colors must be six-digit hex colors.".into())
        }
        Pattern::Lines { speed: value, .. }
        | Pattern::Radar { speed: value, .. }
        | Pattern::LogoBounce { speed: value }
            if !speed(value) =>
        {
            return Err("Test pattern speed must be between 0 and 100.".into())
        }
        Pattern::Text { text, font } if text.trim().is_empty() || font.trim().is_empty() => {
            return Err("Text test pattern requires display text and a font.".into())
        }
        _ => {}
    }
    Ok((
        pattern,
        Overlay {
            motion,
            identify,
            logo,
        },
    ))
}

pub fn validate(value: &Value) -> Result<(), String> {
    parse(value).map(|_| ())
}

/// Animated patterns must be redrawn every output frame.
pub fn is_animated(value: &Value) -> bool {
    matches!(
        value.get("kind").and_then(Value::as_str),
        Some("lines" | "radar" | "logo-bounce" | "audio-video-sync")
    )
}

/// Align the UI and output processes to UTC, then advance monotonically within each process.
pub fn clock_seconds() -> f64 {
    clock_seconds_at(Instant::now())
}

pub(crate) fn clock_seconds_at(now: Instant) -> f64 {
    static CLOCK: OnceLock<(Instant, f64)> = OnceLock::new();
    let (start, seconds) = CLOCK.get_or_init(|| {
        (
            Instant::now(),
            chrono::Utc::now()
                .timestamp_micros()
                .rem_euclid(86_400_000_000) as f64
                / 1_000_000.,
        )
    });
    (seconds + now.saturating_duration_since(*start).as_secs_f64()
        - start.saturating_duration_since(now).as_secs_f64())
    .rem_euclid(86400.)
}

/// The audio/video sync pattern flashes for this part of every second.
pub const SYNC_FLASH_SECONDS: f64 = 0.1;

/// Output content whose screen shows the audio/video sync pattern plays its beep.
pub fn plays_sync_beep(content: &Value) -> bool {
    content
        .get("testPattern")
        .and_then(|pattern| pattern.get("kind"))
        .and_then(Value::as_str)
        == Some("audio-video-sync")
}

fn rgb(color: &str) -> Option<[u8; 3]> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    Some([
        u8::from_str_radix(&hex[4..6], 16).ok()?,
        u8::from_str_radix(&hex[2..4], 16).ok()?,
        u8::from_str_radix(&hex[0..2], 16).ok()?,
    ])
}

fn orbit_logo() -> &'static DynamicImage {
    static LOGO: OnceLock<DynamicImage> = OnceLock::new();
    LOGO.get_or_init(|| {
        image::load_from_memory(include_bytes!("../assets/logo.png"))
            .expect("bundled application icon decodes")
    })
}

fn logo_image(logo: &str, renderer: &mut NativeRenderRuntime) -> Result<DynamicImage, String> {
    if logo == "orbit" {
        return Ok(orbit_logo().clone());
    }
    Ok((*renderer.image_frame(Path::new(logo))?.image).clone())
}

/// Copy `image` scaled to `size` pixels high with its top-left corner at `left`, `top`.
fn blit(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    image: &DynamicImage,
    left: f64,
    top: f64,
    size: u32,
) {
    let scale = size as f64 / image.height().max(1) as f64;
    let scaled = image.resize_exact(
        ((image.width() as f64 * scale).round() as u32).max(1),
        size.max(1),
        FilterType::Triangle,
    );
    for (x, y, pixel) in scaled.pixels() {
        let (px, py) = (left as isize + x as isize, top as isize + y as isize);
        if px < 0 || py < 0 || px as usize >= width || py as usize >= height {
            continue;
        }
        let index = (py as usize * width + px as usize) * 4;
        let alpha = pixel[3] as u32;
        for (channel, source) in [(0, 2), (1, 1), (2, 0)] {
            let current = pixels[index + channel] as u32;
            pixels[index + channel] =
                ((pixel[source] as u32 * alpha + current * (255 - alpha)) / 255) as u8;
        }
    }
}

fn logo_size(width: usize, height: usize) -> u32 {
    (width.min(height) / 5).max(1) as u32
}

/// Triangle wave in `0..=1` used for bouncing positions.
fn bounce(distance: f64) -> f64 {
    let phase = distance.rem_euclid(2.0);
    if phase > 1.0 {
        2.0 - phase
    } else {
        phase
    }
}

fn motion_time((start, phase): (i64, f64), now: i64, speed: f64) -> f64 {
    phase + now.saturating_sub(start) as f64 * speed / 50_000.
}

/// Both processes receive the same phase at the instant a speed change takes effect.
pub fn anchor_pattern_motion(previous: &Value, next: &mut Value) {
    let now = chrono::Utc::now().timestamp_millis();
    let phase = match (
        previous["speed"].as_f64(),
        serde_json::from_value(previous["motion"].clone()),
    ) {
        (Some(speed), Ok(anchor)) if previous["kind"] == next["kind"] => {
            motion_time(anchor, now, speed)
        }
        _ => 0.,
    };
    next["motion"] = json!([now, phase]);
}

// Channel order is BGR, matching the native frame.
fn color_bars(x: usize, y: usize, width: usize, height: usize) -> [u8; 3] {
    const BARS: [[u8; 3]; 7] = [
        [255; 3],
        [0, 255, 255],
        [255, 255, 0],
        [0, 255, 0],
        [255, 0, 255],
        [0, 0, 255],
        [255, 0, 0],
    ];
    let x = x * 112 / width;
    let side = !(14..98).contains(&x);
    match y * 12 / height {
        0..=6 if side => [102; 3],
        0..=6 => BARS[(x - 14) / 12],
        7 => match x {
            0..=13 => [255, 255, 0],
            14..=25 => [96, 32, 0],
            98.. => [255, 0, 0],
            _ => [191; 3],
        },
        8 => match x {
            0..=13 => [0, 255, 255],
            14..=25 => [96, 0, 64],
            98.. => [0, 0, 255],
            _ => [((x - 26) * 255 / 71) as u8; 3],
        },
        _ => {
            [match x {
                0..=13 | 98.. => 32,
                32..=53 => 255,
                72..=75 => 5,
                80..=83 => 12,
                88..=91 => 18,
                _ => 0,
            }; 3]
        }
    }
}

fn sync_chart(x: f64, y: f64, phase: f64, aspect: f64) -> [u8; 3] {
    if y < -0.27 {
        let u = (x - 0.68) * aspect;
        let v = y + 0.61;
        if u * u + v * v < 0.28 * 0.28
            && u.atan2(-v).rem_euclid(std::f64::consts::TAU) > phase * std::f64::consts::TAU
        {
            return [203, 130, 62];
        }
        let flash_x = (x + 0.68) * aspect;
        if phase < SYNC_FLASH_SECONDS && flash_x * flash_x + v * v < 0.24 * 0.24 {
            return [97, 169, 102];
        }
        if x.abs() < 0.34 {
            let slot = (x + 0.34) / 0.17;
            let radius = ((slot.fract() - 0.5) * 0.17 * aspect).hypot(y + 0.56);
            if (radius - 0.112).abs() < 0.007 {
                return [205; 3];
            }
            if radius < 0.11 && slot.floor() == (phase * 4.).floor() && (phase * 4.).fract() < 0.25
            {
                return [97, 169, 102];
            }
        }
    }
    let position = x / 0.91;
    let distance = (y - 0.47).abs();
    if position.abs() <= 1.01 && distance <= 0.17 {
        let tick = position * 30.;
        let cursor = ((phase + 0.5).fract() - 0.5) * 30.;
        if (position * 10. - cursor).abs() < 0.075 {
            return [0, 240, 255];
        }
        if (tick - tick.round()).abs() < 0.105
            && (distance < 0.126 || (tick.round() as i32) % 3 == 0)
        {
            return [190; 3];
        }
    }
    [0; 3]
}

fn sync_labels(
    renderer: &mut NativeRenderRuntime,
    pixels: &mut [u8],
    width: usize,
    height: usize,
    seconds: f64,
    labels: Option<&[String; 2]>,
) {
    let style = json!({"fontFamily":"Arial","textHorizontalAlign":"center","textVerticalAlign":"middle","bold":false});
    let mut caption = |text: &str, x: f64, y: f64, w: f64, size: f64, level: u8| {
        let h = size * 1.6;
        renderer.draw_text_box(
            pixels,
            width,
            height,
            text,
            ((x - w / 2.) * width as f64).round() as isize,
            ((y - h / 2.) * height as f64).round() as isize,
            (w * width as f64).round() as usize,
            (h * height as f64).ceil() as usize,
            (size * height as f64).max(1.) as f32,
            [level, level, level, 255],
            style.as_object().expect("sync chart style"),
        );
    };
    let frame = (seconds * 30.).floor() as u64;
    caption(
        &format!(
            "{:02}:{:02}:{:02}:{:02}",
            frame / 108000,
            frame / 1800 % 60,
            frame / 30 % 60,
            frame % 30
        ),
        0.5,
        0.077,
        0.42,
        0.046,
        175,
    );
    if let Some([video, audio]) = labels {
        caption(video, 0.14, 0.53, 0.27, 0.038, 245);
        caption(audio, 0.86, 0.53, 0.27, 0.038, 245);
    }
    caption("ms", 0.5, 0.573, 0.2, 0.032, 170);
    caption("30 fps", 0.5, 0.924, 0.26, 0.031, 225);
    for step in -5..=5 {
        let x = 0.5 + f64::from(step) * 0.091;
        let ms = (f64::from(step) * 2000. / 30.).round() as i32;
        caption(&format!("{ms:+}"), x, 0.62, 0.09, 0.026, 160);
        caption(&format!("{:+}", step * 2), x, 0.863, 0.08, 0.032, 230);
    }
}

fn grid_axis(length: usize, spacing: usize) -> Vec<u8> {
    let mut marks = vec![0; length];
    for (index, point) in (0..length).step_by(spacing).enumerate() {
        marks[point] = if index.is_multiple_of(5) { 2 } else { 1 };
    }
    marks
}

fn fill_bgra(pixels: &mut [u8], color: [u8; 3]) {
    if pixels.is_empty() {
        return;
    }
    pixels[..4].copy_from_slice(&[color[0], color[1], color[2], 255]);
    let mut filled = 4;
    while filled < pixels.len() {
        let count = filled.min(pixels.len() - filled);
        pixels.copy_within(..count, filled);
        filled += count;
    }
}

/// A pass translates a straight line. Only its narrow span needs coverage calculations.
fn sweep(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    travel: f64,
    ink: [u8; 3],
    paper: [u8; 3],
) {
    fill_bgra(pixels, paper);
    let pass = travel / 2.;
    let angle = pass.floor().rem_euclid(8.) * std::f64::consts::FRAC_PI_4;
    let (sin, cos) = angle.sin_cos();
    let (cx, cy) = (width as f64 / 2., height as f64 / 2.);
    let extent = cos.abs() * cx + sin.abs() * cy;
    let position = (pass.fract() * 2. - 1.) * extent;
    let radius = (cy / 360.).max(0.7);
    let blend = |distance: f64| {
        let coverage = (radius + 0.5 - distance.abs()).clamp(0., 1.);
        std::array::from_fn(|i| {
            (f64::from(paper[i]) + (f64::from(ink[i]) - f64::from(paper[i])) * coverage).round()
                as u8
        })
    };
    for (y, row) in pixels.chunks_exact_mut(width * 4).enumerate() {
        let offset = position - (y as f64 - cy) * sin;
        if cos.abs() < 1e-8 {
            if offset.abs() < radius + 0.5 {
                fill_bgra(row, blend(offset));
            }
            continue;
        }
        let center = cx + offset / cos;
        let half = (radius + 0.5) / cos.abs();
        let start = ((center - half).ceil() as usize).min(width);
        let end = ((center + half).ceil() as usize).min(width);
        for x in start..end {
            row[x * 4..x * 4 + 3].copy_from_slice(&blend((x as f64 - center) * cos));
        }
    }
}

pub fn render(
    value: &Value,
    width: usize,
    height: usize,
    seconds: f64,
    label: &str,
    renderer: &mut NativeRenderRuntime,
) -> Result<Vec<u8>, String> {
    let (pattern, overlay) = parse(value)?;
    let size = width
        .checked_mul(height)
        .and_then(|size| size.checked_mul(4))
        .filter(|size| *size <= 256 * 1024 * 1024)
        .ok_or("Test pattern dimensions exceed the native frame limit.")?;
    if width == 0 || height == 0 {
        return Err("Test pattern dimensions must be positive.".into());
    }
    let mut pixels = vec![0; size];
    let (ink, paper) = match &pattern {
        Pattern::Lines {
            color, background, ..
        }
        | Pattern::Radar {
            color, background, ..
        } => (
            rgb(color).expect("validated color"),
            rgb(background).expect("validated background"),
        ),
        Pattern::Custom { color } => (rgb(color).expect("validated color"), [0; 3]),
        _ => ([255; 3], [0; 3]),
    };
    let travel = match &pattern {
        Pattern::Lines { speed, .. }
        | Pattern::Radar { speed, .. }
        | Pattern::LogoBounce { speed } => match overlay.motion {
            Some(anchor) => motion_time(anchor, chrono::Utc::now().timestamp_millis(), *speed),
            None => seconds * speed / 50.,
        },
        _ => 0.,
    };
    if matches!(pattern, Pattern::Lines { .. }) {
        sweep(&mut pixels, width, height, travel, ink, paper);
    } else {
        let cx = width as f64 / 2.0;
        let cy = height as f64 / 2.0;
        let grid = match &pattern {
            Pattern::Grid {
                spacing,
                grid: true,
                ..
            }
            | Pattern::Focus {
                spacing,
                grid: true,
            }
            | Pattern::Radar {
                spacing,
                grid: true,
                ..
            } => Some((grid_axis(width, *spacing), grid_axis(height, *spacing))),
            _ => None,
        };
        let radar_angle = (travel * std::f64::consts::TAU / 4.).rem_euclid(std::f64::consts::TAU);
        for y in 0..height {
            for x in 0..width {
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                let grid_mark = || {
                    grid.as_ref()
                        .map_or(0, |(columns, rows)| columns[x].max(rows[y]))
                };
                let color = match &pattern {
                    Pattern::Bars {} => color_bars(x, y, width, height),
                    Pattern::Grayscale {} => {
                        let ramp = x * 255 / (width - 1).max(1);
                        let step = (x * 24 / width) * 255 / 23;
                        let divider = x > 0 && x * 24 / width != (x - 1) * 24 / width;
                        [match y * 4 / height {
                            0 => 255 - ramp,
                            1 if divider => (255 - step) * 3 / 4,
                            2 if divider => step * 3 / 4,
                            1 => 255 - step,
                            2 => step,
                            _ => ramp,
                        } as u8; 3]
                    }
                    Pattern::Black { level } | Pattern::White { level } => {
                        [(*level * 255.0 / 100.0).round() as u8; 3]
                    }
                    Pattern::Custom { .. } => ink,
                    Pattern::Grid {
                        center_circle,
                        center_lines,
                        inverted,
                        ..
                    } => {
                        let radius = cx.min(cy) - 1.;
                        let stroke = (cy / 360.).max(0.75);
                        let circle = |x: f64| (x.hypot(dy) - radius).abs() <= stroke;
                        let mark =
                            if *center_circle && (circle(dx) || circle(dx.abs() - 2. * radius)) {
                                [0, 255, 255]
                            } else if *center_lines
                                && (dy.abs() * cx - dx.abs() * cy).abs() < cx * stroke
                            {
                                [0, 220, 0]
                            } else if *center_lines && (x == width / 2 || y == height / 2) {
                                [255; 3]
                            } else if grid_mark() != 0 {
                                if grid_mark() == 2 {
                                    [180, 90, 180]
                                } else {
                                    [84; 3]
                                }
                            } else {
                                [0; 3]
                            };
                        if *inverted {
                            mark.map(|v| 255 - v)
                        } else {
                            mark
                        }
                    }
                    Pattern::Focus { .. } => {
                        let dark = (dx < 0.) == (dy < 0.);
                        let center = dx * dx + dy * dy <= (cy * 0.7).powi(2);
                        let u = if center { dx } else { cx - dx.abs() };
                        let v = if center { dy } else { cy - dy.abs() };
                        let star = center || u * u + v * v <= (cy * 0.39).powi(2);
                        let spoke = star && (v.atan2(u) * 32.).sin() > 0.68;
                        let level = if spoke {
                            255
                        } else if grid_mark() != 0 {
                            38
                        } else {
                            0
                        };
                        [if dark { level } else { 255 - level }; 3]
                    }
                    Pattern::Lines { .. } => unreachable!("line sweeps are rendered by span"),
                    Pattern::Radar { .. } => {
                        let foreground = ink;
                        let back = paper;
                        if grid_mark() != 0 {
                            back.map(|value| if value < 128 { value + 48 } else { value - 48 })
                        } else {
                            // The sweep leaves a fading trail behind its leading edge.
                            let angle = dy.atan2(dx).rem_euclid(std::f64::consts::TAU);
                            let behind = (radar_angle - angle).rem_euclid(std::f64::consts::TAU);
                            let strength = (1.0 - behind / (std::f64::consts::PI / 2.0)).max(0.0);
                            std::array::from_fn(|channel| {
                                (back[channel] as f64
                                    + (foreground[channel] as f64 - back[channel] as f64)
                                        * strength)
                                    .round() as u8
                            })
                        }
                    }
                    Pattern::LogoBounce { .. } => [0; 3],
                    Pattern::Text { .. } => {
                        if x < width / 2 {
                            [0; 3]
                        } else {
                            [255; 3]
                        }
                    }
                    Pattern::AudioVideoSync { .. } => {
                        sync_chart(dx / cx, dy / cy, seconds.fract(), cx / cy)
                    }
                };
                pixels[(y * width + x) * 4..(y * width + x) * 4 + 4]
                    .copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }
    if let Pattern::AudioVideoSync { labels } = &pattern {
        sync_labels(
            renderer,
            &mut pixels,
            width,
            height,
            seconds,
            labels.as_ref(),
        );
    }
    let size = logo_size(width, height);
    match &pattern {
        Pattern::LogoBounce { .. } => {
            let image = logo_image(overlay.logo.as_deref().unwrap_or("orbit"), renderer)?;
            let logo_width = image.width() as f64 * size as f64 / image.height().max(1) as f64;
            let travel = travel / 3.0;
            let left = bounce(travel) * (width as f64 - logo_width).max(0.0);
            let top = bounce(travel * 0.7) * (height as f64 - size as f64).max(0.0);
            blit(&mut pixels, width, height, &image, left, top, size);
        }
        Pattern::Text { text, font } => {
            let style = json!({"fontFamily":font,"bold":false,"textHorizontalAlign":"left","textVerticalAlign":"middle"});
            let style = style.as_object().expect("text style object");
            let half = width / 2;
            let padding = (width / 100).max(1);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            // Draw a single line at each nominal point size. Clip at the polarity boundary.
            for (side, sizes) in [
                [24, 36, 48, 60, 72, 90, 120, 150, 180],
                [180, 150, 120, 90, 72, 60, 48, 36, 24],
            ]
            .iter()
            .enumerate()
            {
                let mut top = 0;
                let mut total = 0;
                for &pt in sizes {
                    total += pt + 12;
                    let row_height = height * total / 888 - top;
                    let font_size = (height as f32 * pt as f32 / 1080.).max(1.);
                    let line = format!("{pt}pt {text}");
                    let mut row = vec![0; width * row_height * 4];
                    renderer.draw_text_box(
                        &mut row,
                        width,
                        row_height,
                        &line,
                        padding as isize,
                        0,
                        width.saturating_sub(padding),
                        row_height,
                        font_size,
                        [255; 4],
                        style,
                    );
                    for y in 0..row_height {
                        let start = ((top + y) * width + side * half) * 4;
                        for (pixel, glyph) in pixels[start..start + half * 4]
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(row[y * width * 4..].as_chunks::<4>().0)
                        {
                            let ink = glyph[3];
                            pixel[..3].fill(if side == 0 { ink } else { 255 - ink });
                        }
                    }
                    top += row_height;
                }
            }
        }
        _ => {
            if let Some(logo) = &overlay.logo {
                let image = logo_image(logo, renderer)?;
                let logo_width = image.width() as f64 * size as f64 / image.height().max(1) as f64;
                blit(
                    &mut pixels,
                    width,
                    height,
                    &image,
                    (width as f64 - logo_width) / 2.0,
                    (height as f64 - size as f64) / 2.0,
                    size,
                );
            }
        }
    }
    if overlay.identify && !label.trim().is_empty() {
        let band = (height / 6).max(1);
        renderer.draw_text_box(
            &mut pixels,
            width,
            height,
            label,
            0,
            (height - band) as isize,
            width,
            band,
            (band as f32 / 2.0).max(1.0),
            [0, 255, 255, 255],
            json!({"fontFamily": "Arial", "textHorizontalAlign": "center", "textVerticalAlign": "middle"})
                .as_object()
                .expect("identify style object"),
        );
    }
    Ok(pixels)
}

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::f32::consts::TAU;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::{Command, Stdio};

pub const LIBRARY_ID: &str = "orbit-content";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SaveRequest {
    pub id: Option<String>,
    pub title: String,
    pub design: Design,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Design {
    pub dark_color: String,
    pub light_color: String,
    pub speed: f32,
    pub intensity: f32,
}

impl Default for Design {
    fn default() -> Self {
        Self {
            dark_color: "#080d28".into(),
            light_color: "#7252d1".into(),
            speed: 1.0,
            intensity: 0.65,
        }
    }
}

impl Design {
    pub fn preview(&self, seconds: f32) -> Result<Vec<u8>, String> {
        let (width, height) = PREVIEW_SIZE;
        let wave = Wave::new(self, width, height)?;
        let mut pixels = vec![0; width as usize * height as usize * 4];
        wave.paint(seconds * self.speed / 8.0, &mut pixels);
        Ok(pixels)
    }
}

pub const PREVIEW_SIZE: (u32, u32) = (480, 270);

struct Wave {
    columns: Vec<(f32, f32)>,
    rows: Vec<(f32, f32)>,
    palette: [[u8; 4]; 256],
    intensity: f32,
}

fn color_channels(color: &str) -> Result<[u8; 3], String> {
    let hex = color
        .strip_prefix('#')
        .filter(|text| text.len() == 6 && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("Background colors must use #RRGGBB.")?;
    let value = u32::from_str_radix(hex, 16).map_err(|error| error.to_string())?;
    Ok([value as u8, (value >> 8) as u8, (value >> 16) as u8])
}

impl Wave {
    fn new(design: &Design, width: u32, height: u32) -> Result<Self, String> {
        if !(0.5..=2.0).contains(&design.speed) || !(0.0..=1.0).contains(&design.intensity) {
            return Err("Background speed or intensity is out of range.".into());
        }
        let dark = color_channels(&design.dark_color)?;
        let light = color_channels(&design.light_color)?;
        let palette = std::array::from_fn(|index| {
            let amount = index as f32 / 255.0;
            let blend = |channel: usize| {
                (f32::from(dark[channel]) * (1.0 - amount) + f32::from(light[channel]) * amount)
                    .round() as u8
            };
            [blend(0), blend(1), blend(2), 255]
        });
        Ok(Self {
            columns: (0..width)
                .map(|x| (x as f32 / width as f32 * TAU * 0.72).sin_cos())
                .collect(),
            rows: (0..height)
                .map(|y| (y as f32 / height as f32 * TAU * 0.92).sin_cos())
                .collect(),
            palette,
            intensity: design.intensity,
        })
    }

    fn paint(&self, turns: f32, pixels: &mut [u8]) {
        let (sine, cosine) = (turns.rem_euclid(1.0) * TAU).sin_cos();
        for (&(row_sine, row_cosine), row) in self
            .rows
            .iter()
            .zip(pixels.chunks_exact_mut(self.columns.len() * 4))
        {
            let bend = row_sine * cosine - row_cosine * sine;
            let phase = (row_cosine * 1.3 + bend * self.intensity * 1.4).sin_cos();
            let a = phase.0 * cosine + phase.1 * sine;
            let b = phase.1 * cosine - phase.0 * sine;
            let (row, _) = row.as_chunks_mut::<4>();
            for (&(column_sine, column_cosine), pixel) in self.columns.iter().zip(row) {
                let light = 0.5 + 0.5 * (column_sine * b + column_cosine * a);
                let glow = light * light * (0.25 + 0.75 * self.intensity);
                *pixel = self.palette[(glow * 255.0).round() as usize];
            }
        }
    }
}

pub(crate) fn encode(design: &Design, path: &Path) -> Result<(), String> {
    const WIDTH: usize = 1280;
    const HEIGHT: usize = 720;
    const FPS: f32 = 30.0;
    let wave = Wave::new(design, WIDTH as u32, HEIGHT as u32)?;
    let frames = (8.0 / design.speed * FPS).round() as usize;
    let mut command = Command::new(ffmpeg_sidecar::paths::ffmpeg_path());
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
            "1280x720",
            "-framerate",
            "30",
        ])
        .args([
            "-i", "pipe:0", "-c:v", "libx264", "-preset", "veryfast", "-crf", "17",
        ])
        .args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"])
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
    let write = (|| {
        let mut input = BufWriter::new(child.stdin.take().ok_or("The encoder has no input.")?);
        let mut pixels = vec![0; WIDTH * HEIGHT * 4];
        for index in 0..frames {
            wave.paint(index as f32 / frames as f32, &mut pixels);
            input
                .write_all(&pixels)
                .map_err(|error| error.to_string())?;
        }
        input.flush().map_err(|error| error.to_string())
    })();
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

pub(crate) fn media_patch(
    workspace: &Value,
    id: Option<&str>,
    title: &str,
    design: &Value,
    source: &Path,
) -> Result<(Value, String), String> {
    let media_type = if design["playback"] == "live" {
        "image"
    } else {
        "video"
    };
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
            .find(|item| {
                item["id"] == id
                    && item["motionBackground"].is_object()
                    && item["motionBackground"]["engine"] == design["engine"]
            })
            .ok_or("This moving background no longer exists.")?;
        item["title"] = json!(title);
        item["type"] = json!(media_type);
        item["sourcePath"] = json!(source);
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
            "sourcePath": source, "motionBackground": design, "backgroundPlayback": "loop",
            "backgroundBehavior": "background", "backgroundScale": "fill"
        }));
        id
    };
    Ok((json!({"media": media, "mediaLibraries": libraries}), id))
}

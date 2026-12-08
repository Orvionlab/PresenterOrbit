use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_DEVICES: usize = 64;
const MAX_NAME_CHARS: usize = 256;
const MAX_LISTING_BYTES: u64 = 256 * 1024;
const MAX_FORMATS: usize = 1024;

#[cfg(target_os = "linux")]
mod v4l2;

/// A capture device (as the OS lists it) plus the one format FFmpeg is asked to deliver.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CameraSource {
    pub device_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CameraMode {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

impl CameraMode {
    fn is_supported(self) -> bool {
        (16..=4096).contains(&self.width)
            && (16..=4096).contains(&self.height)
            && u64::from(self.width) * u64::from(self.height) <= 8_294_400
            && (1.0..=120.0).contains(&self.fps)
    }

    pub fn label(self) -> String {
        let fps = format!("{:.3}", self.fps);
        format!(
            "{} x {} @ {} fps",
            self.width,
            self.height,
            fps.trim_end_matches('0').trim_end_matches('.')
        )
    }

    pub fn source(self, device_name: String) -> CameraSource {
        CameraSource {
            device_name,
            width: self.width,
            height: self.height,
            fps: self.fps,
        }
    }
}

impl CameraSource {
    pub fn mode(&self) -> CameraMode {
        CameraMode {
            width: self.width,
            height: self.height,
            fps: self.fps,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

pub fn host() -> Platform {
    if cfg!(windows) {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::MacOs
    } else {
        Platform::Linux
    }
}

fn validate_device_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err("Camera device name is required and cannot contain control characters.".into());
    }
    Ok(())
}

pub fn validate_source(source: &CameraSource) -> Result<(), String> {
    validate_device_name(&source.device_name)?;
    if !source.mode().is_supported() {
        return Err("Camera width, height and frame rate are outside the supported range.".into());
    }
    Ok(())
}

/// FFmpeg input options that open the device; the caller appends the common output options.
pub fn input_args(platform: Platform, source: &CameraSource) -> Vec<String> {
    let size = format!("{}x{}", source.width, source.height);
    let fps = source.fps.to_string();
    let (format, device) = match platform {
        Platform::Windows => ("dshow", format!("video={}", source.device_name)),
        Platform::MacOs => ("avfoundation", source.device_name.clone()),
        Platform::Linux => ("v4l2", source.device_name.clone()),
    };
    let mut args: Vec<String> = [
        "-f",
        format,
        "-video_size",
        size.as_str(),
        "-framerate",
        fps.as_str(),
        "-i",
    ]
    .map(String::from)
    .into();
    args.push(device);
    args
}

fn strip_log_prefix(line: &str) -> &str {
    if line.starts_with('[') {
        if let Some(end) = line.find("] ") {
            if line[..end].contains(" @ ") {
                return &line[end + 2..];
            }
        }
    }
    line
}

fn finish(mut names: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names.retain(|name| {
        !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS && seen.insert(name.clone())
    });
    names.truncate(MAX_DEVICES);
    names
}

/// Handles FFmpeg's tagged `"name" (video)` lines and the older untagged section layout.
pub fn parse_dshow(output: &str) -> Vec<String> {
    let mut in_video_section = false;
    let mut names = Vec::new();
    for line in output.lines().map(strip_log_prefix) {
        if line.contains("DirectShow video devices") {
            in_video_section = true;
        } else if line.contains("DirectShow audio devices") {
            in_video_section = false;
        }
        let Some(rest) = line.trim().strip_prefix('"') else {
            continue;
        };
        let Some(end) = rest.rfind('"') else { continue };
        let is_video = match rest[end + 1..].trim() {
            "" => in_video_section,
            tag => tag.contains("video"),
        };
        if is_video {
            names.push(rest[..end].to_string());
        }
    }
    finish(names)
}

pub fn parse_avfoundation(output: &str) -> Vec<String> {
    let mut in_video_section = false;
    let mut names = Vec::new();
    for line in output.lines().map(strip_log_prefix) {
        if line.contains("AVFoundation video devices") {
            in_video_section = true;
        } else if line.contains("AVFoundation audio devices") {
            in_video_section = false;
        }
        let Some(entry) = line.trim().strip_prefix('[') else {
            continue;
        };
        let Some((index, name)) = entry.split_once("] ") else {
            continue;
        };
        if in_video_section
            && !index.is_empty()
            && index.bytes().all(|byte| byte.is_ascii_digit())
            && !name.starts_with("Capture screen")
        {
            names.push(name.trim().to_string());
        }
    }
    finish(names)
}

/// Accepts directory entry names such as `video0`; metadata-only nodes are not distinguished.
pub fn parse_v4l2(entries: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut indexes: Vec<u32> = entries
        .into_iter()
        .filter_map(|entry| entry.strip_prefix("video")?.parse().ok())
        .collect();
    indexes.sort_unstable();
    finish(
        indexes
            .into_iter()
            .map(|index| format!("/dev/video{index}"))
            .collect(),
    )
}

pub fn list_devices() -> Result<Vec<String>, String> {
    let platform = host();
    if platform == Platform::Linux {
        let entries = std::fs::read_dir("/dev")
            .map_err(|error| format!("Camera devices could not be listed: {error}"))?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok());
        return Ok(parse_v4l2(entries));
    }
    let list_args: &[&str] = match platform {
        Platform::Windows => &["-f", "dshow", "-list_devices", "true", "-i", "dummy"],
        _ => &["-f", "avfoundation", "-list_devices", "true", "-i", ""],
    };
    let listing = ffmpeg_listing(list_args)?;
    Ok(if platform == Platform::Windows {
        parse_dshow(&listing)
    } else {
        parse_avfoundation(&listing)
    })
}

/// DirectShow exposes size and frame interval endpoints. Only use the combinations it reports.
pub fn parse_dshow_formats(output: &str) -> Vec<CameraMode> {
    let mut modes = Vec::new();
    for line in output.lines().map(strip_log_prefix) {
        if line.contains("unknown compression type") {
            continue;
        }
        let Some((_, capabilities)) = line.split_once(" min s=") else {
            continue;
        };
        let Some((min, max)) = capabilities.split_once(" max s=") else {
            continue;
        };
        for endpoint in [min, max] {
            let mode = (|| {
                let (size, rate) = endpoint.split_once(" fps=")?;
                let (width, height) = size.split_once('x')?;
                let fps: f64 = rate.split_whitespace().next()?.parse().ok()?;
                Some(CameraMode {
                    width: width.parse().ok()?,
                    height: height.parse().ok()?,
                    fps,
                })
            })();
            modes.extend(mode);
        }
    }
    finish_formats(modes)
}

pub fn parse_avfoundation_formats(output: &str) -> Vec<CameraMode> {
    let modes = output
        .lines()
        .filter_map(|line| {
            let (size, rates) = strip_log_prefix(line).trim().split_once("@[")?;
            let (width, height) = size.split_once('x')?;
            let rates = rates.strip_suffix("]fps")?;
            // FFmpeg's AVFoundation input configures the maximum frame rate of a matching range.
            let fps = rates.split_whitespace().nth(1)?.parse().ok()?;
            Some(CameraMode {
                width: width.parse().ok()?,
                height: height.parse().ok()?,
                fps,
            })
        })
        .collect();
    finish_formats(modes)
}

fn finish_formats(mut modes: Vec<CameraMode>) -> Vec<CameraMode> {
    modes.retain(|mode| mode.is_supported());
    modes.sort_by(|a, b| {
        (a.width, a.height)
            .cmp(&(b.width, b.height))
            .then_with(|| a.fps.total_cmp(&b.fps))
    });
    modes.dedup();
    modes.truncate(MAX_FORMATS);
    modes
}

pub fn list_formats(device: &str) -> Result<Vec<CameraMode>, String> {
    validate_device_name(device)?;
    #[cfg(target_os = "linux")]
    {
        if !device.strip_prefix("/dev/video").is_some_and(|index| {
            !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())
        }) {
            return Err("A V4L2 camera must be a /dev/video device.".into());
        }
        v4l2::list_formats(device).map(finish_formats)
    }
    #[cfg(target_os = "macos")]
    {
        let input = format!("{device}:none");
        // An impossible size makes AVFoundation enumerate modes without starting a stream.
        let listing = ffmpeg_listing(&["-f", "avfoundation", "-video_size", "1x1", "-i", &input])?;
        let modes = parse_avfoundation_formats(&listing);
        if modes.is_empty() {
            return Err("AVFoundation reported no usable formats for this camera.".into());
        }
        Ok(modes)
    }
    #[cfg(windows)]
    {
        let input = format!("video={device}");
        let listing = ffmpeg_listing(&["-f", "dshow", "-list_options", "true", "-i", &input])?;
        let modes = parse_dshow_formats(&listing);
        if modes.is_empty() {
            return Err("DirectShow reported no usable formats for this camera.".into());
        }
        Ok(modes)
    }
}

fn ffmpeg_listing(args: &[&str]) -> Result<String, String> {
    if !ffmpeg_sidecar::command::ffmpeg_is_installed() {
        return Err(
            "FFmpeg is unavailable; camera discovery requires the installed FFmpeg.".into(),
        );
    }
    let mut command = Command::new(ffmpeg_sidecar::paths::ffmpeg_path());
    command
        .args(["-hide_banner", "-nostdin"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("FFmpeg could not list camera devices: {error}"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or("FFmpeg camera listing is unavailable.")?;
    let reader = std::thread::spawn(move || {
        let mut listing = Vec::new();
        stderr.take(MAX_LISTING_BYTES).read_to_end(&mut listing)?;
        Ok::<_, std::io::Error>(listing)
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while !reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let completed = reader.is_finished();
    let _ = child.kill();
    let _ = child.wait();
    let listing = reader
        .join()
        .map_err(|_| "FFmpeg camera listing stopped.")?
        .map_err(|error| format!("FFmpeg camera listing failed: {error}"))?;
    if !completed {
        return Err("FFmpeg camera listing timed out.".into());
    }
    // Enumeration uses a dummy or unopened input, so FFmpeg's exit status is not meaningful.
    Ok(String::from_utf8_lossy(&listing).into_owned())
}

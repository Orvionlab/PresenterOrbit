use crate::{motion_background, workspace, Host};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Cursor, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use uuid::Uuid;

pub const CREDIT: &str = "Backgrounds by Peek MBG Designer · Audiopeek";
pub const ENABLED_SETTING: &str = "peekMotionDesignerEnabled";
const MAX_HEADERS: u64 = 8192;
const MAX_VIDEO: u64 = 256 * 1024 * 1024;
const SESSION_TIME: Duration = Duration::from_secs(2 * 60 * 60);
const HEADER_TIMEOUT: Duration = Duration::from_secs(3);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONNECTIONS: usize = 12;
const LIVE_SIZE: (u32, u32) = (1280, 720);
const LIVE_RETENTION: Duration = Duration::from_secs(5);

#[derive(Serialize)]
pub struct Labels<'a> {
    pub name: &'a str,
    pub save: &'a str,
    pub save_live: &'a str,
    pub saving_live: &'a str,
    pub preview_error: &'a str,
    pub saved: &'a str,
    pub saving: &'a str,
    pub retry: &'a str,
    pub download: &'a str,
    pub unreachable: &'a str,
}

pub fn enabled(settings: &Value) -> bool {
    settings["generalSettings"][ENABLED_SETTING] != false
}

macro_rules! designer_file {
    ($path:literal) => {
        include_bytes!(concat!("../../../vendor/peek-mbg/", $path))
    };
}

const HTML: &[u8] = designer_file!("index.html");
const PLAYBACK_HTML: &[u8] = include_bytes!("motion_player.html");
const PLAYBACK_JS: &[u8] = include_bytes!("motion_player.js");

fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let (kind, bytes): (&str, &[u8]) = match path {
        "" => ("text/html; charset=utf-8", HTML),
        "css/tokens.css" => ("text/css", designer_file!("css/tokens.css")),
        "css/app.css" => ("text/css", designer_file!("css/app.css")),
        "js/main.js" => ("text/javascript", designer_file!("js/main.js")),
        "lib/index.js" => ("text/javascript", designer_file!("lib/index.js")),
        "lib/design.js" => ("text/javascript", designer_file!("lib/design.js")),
        "lib/engine.js" => ("text/javascript", designer_file!("lib/engine.js")),
        "lib/looks.js" => ("text/javascript", designer_file!("lib/looks.js")),
        "lib/shader.js" => ("text/javascript", designer_file!("lib/shader.js")),
        "lib/exporter.js" => ("text/javascript", designer_file!("lib/exporter.js")),
        "lib/vendor/mp4-muxer.mjs" => (
            "text/javascript",
            designer_file!("lib/vendor/mp4-muxer.mjs"),
        ),
        "lib/vendor/webm-muxer.mjs" => (
            "text/javascript",
            designer_file!("lib/vendor/webm-muxer.mjs"),
        ),
        "LICENSE" => ("text/plain; charset=utf-8", designer_file!("LICENSE")),
        "LICENSING.md" => ("text/plain; charset=utf-8", designer_file!("LICENSING.md")),
        "THIRD_PARTY_NOTICES.md" => (
            "text/plain; charset=utf-8",
            designer_file!("THIRD_PARTY_NOTICES.md"),
        ),
        "lib/vendor/LICENSE-mp4-muxer" => (
            "text/plain; charset=utf-8",
            designer_file!("lib/vendor/LICENSE-mp4-muxer"),
        ),
        "lib/vendor/LICENSE-webm-muxer" => (
            "text/plain; charset=utf-8",
            designer_file!("lib/vendor/LICENSE-webm-muxer"),
        ),
        _ => return None,
    };
    Some((kind, bytes))
}

pub struct Session {
    url: String,
    pub uploads: Receiver<Upload>,
    _lifetime: Sender<()>,
}

impl Session {
    /// Serves one editor on loopback. Dropping the session disconnects its listener.
    pub fn start(title: &str, code: Option<&str>, labels: &Labels<'_>) -> Result<Self, String> {
        if let Some(code) = code {
            validate_design(code)?;
        }
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| error.to_string())?;
        listener
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        let address = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .to_string();
        let token = format!("/{}/", Uuid::new_v4().simple());
        let config = format!(
            "export default {};",
            json!({"title": title, "code": code, "credit": CREDIT, "labels": labels})
        );
        let (sender, uploads) = mpsc::channel();
        let (lifetime, monitor) = mpsc::channel::<()>();
        let url = format!("http://{address}{token}");
        thread::Builder::new()
            .name("orbit-motion-designer".into())
            .spawn(move || {
                let active = AtomicUsize::new(0);
                thread::scope(|scope| {
                    let expires = Instant::now() + SESSION_TIME;
                    while Instant::now() < expires {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                if active.load(Ordering::Relaxed) < MAX_CONNECTIONS {
                                    active.fetch_add(1, Ordering::Relaxed);
                                    let active = &active;
                                    let (address, token, config, sender) =
                                        (&address, &token, &config, &sender);
                                    scope.spawn(move || {
                                        serve(
                                            stream,
                                            address,
                                            token,
                                            Page::Editor {
                                                config,
                                                uploads: sender,
                                            },
                                        );
                                        active.fetch_sub(1, Ordering::Relaxed);
                                    });
                                }
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                            Err(_) => break,
                        }
                        if matches!(
                            monitor.recv_timeout(Duration::from_millis(15)),
                            Err(mpsc::RecvTimeoutError::Disconnected)
                        ) {
                            break;
                        }
                    }
                    drop(listener);
                });
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            url,
            uploads,
            _lifetime: lifetime,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

pub struct Upload {
    _directory: TempDir,
    path: PathBuf,
    title: String,
    code: String,
    live: bool,
    reply: Sender<Result<(), String>>,
}

impl Upload {
    pub fn save(
        self,
        host: &Host,
        workspace_path: &str,
        id: Option<&str>,
    ) -> Result<Value, String> {
        let result = self.store(host, workspace_path, id);
        let _ = self
            .reply
            .send(result.as_ref().map(|_| ()).map_err(Clone::clone));
        result
    }

    fn store(&self, host: &Host, workspace_path: &str, id: Option<&str>) -> Result<Value, String> {
        if self.live {
            let preview =
                image::ImageReader::open(&self.path).map_err(|error| error.to_string())?;
            if preview.into_dimensions().ok() != Some((480, 270)) {
                return Err("The live background preview must be 480 × 270.".into());
            }
            image::open(&self.path)
                .map_err(|error| format!("Invalid live background preview: {error}"))?;
        } else {
            let metadata = crate::media_metadata::probe(&json!(self.path))?;
            if !matches!(
                (metadata["width"].as_f64(), metadata["height"].as_f64()),
                (Some(64.0..=7680.0), Some(64.0..=4320.0))
            ) || !metadata["durationSeconds"]
                .as_f64()
                .is_some_and(|duration| (0.0..=185.0).contains(&duration) && duration > 0.0)
                || metadata["hasAudio"] != false
            {
                return Err("The designer must upload a silent background video with valid dimensions and duration.".into());
            }
        }
        let state = host.state::<crate::AppState>();
        let path = crate::active_workspace(state, json!(workspace_path))?;
        let mut io = crate::lock_workspace_io(state)?;
        io.require_active(&path)?;
        let current = workspace::read_workspace(&path)?;
        let mut design = json!({"engine": "peek-mbg", "code": self.code});
        if self.live {
            design["playback"] = json!("live");
        }
        let (patch, id) =
            motion_background::media_patch(&current, id, &self.title, &design, &self.path)?;
        let saved = workspace::save_workspace(&path, &patch)?;
        let revision = io.advance_revision(&path);
        let mut response = crate::saved_patch_response(&path, saved, &patch, revision)?;
        response["motionBackgroundId"] = json!(id);
        Ok(response)
    }
}

fn validate_design(code: &str) -> Result<(), String> {
    if code.len() > 4096 {
        return Err("The background design is too large.".into());
    }
    let values = URL_SAFE_NO_PAD
        .decode(code)
        .map_err(|_| "Invalid background design code.")?;
    let design: Value =
        serde_json::from_slice(&values).map_err(|_| "Invalid background design.")?;
    let colors = design["colors"].as_array();
    if !matches!(
        design["look"].as_str(),
        Some(
            "aurora"
                | "flow"
                | "mesh"
                | "rays"
                | "lines"
                | "bokeh"
                | "smoke"
                | "orb"
                | "cross"
                | "bands"
                | "vortex"
                | "sphere"
                | "pools"
                | "beams"
                | "chrome"
                | "horizon"
        )
    ) || !matches!(
        design["finish"].as_str(),
        Some(
            "none"
                | "reeded"
                | "halftone"
                | "mosaic"
                | "prism"
                | "ripple"
                | "blinds"
                | "frosted"
                | "bloom"
                | "mirror"
                | "panels"
        )
    ) || !design["loopSecs"]
        .as_f64()
        .is_some_and(|duration| (4.0..=30.0).contains(&duration))
        || !colors.is_some_and(|colors| colors.len() == 4 && colors.iter().all(is_color))
        || !is_color(&design["bg"])
    {
        return Err("The background design contains invalid settings.".into());
    }
    Ok(())
}

fn is_color(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|color| color.strip_prefix('#'))
        .is_some_and(|digits| {
            digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

#[derive(Clone, Copy)]
enum Page<'a> {
    Editor {
        config: &'a str,
        uploads: &'a Sender<Upload>,
    },
    Playback(&'a LiveFrames),
}

fn serve(mut stream: TcpStream, address: &str, prefix: &str, page: Page<'_>) {
    // On Windows an accepted socket can inherit the non-blocking listener mode.
    if stream.set_nonblocking(false).is_err()
        || stream.set_read_timeout(Some(HEADER_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(UPLOAD_TIMEOUT)).is_err()
    {
        return;
    }
    let (status, kind, body) = route(&mut BufReader::new(&stream), address, prefix, page)
        .unwrap_or_else(|error| {
            (
                "400 Bad Request",
                "text/plain; charset=utf-8",
                error.into_bytes().into(),
            )
        });
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; frame-ancestors 'none'\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(&body);
}

type Reply = (&'static str, &'static str, std::borrow::Cow<'static, [u8]>);

fn route(
    input: &mut BufReader<&TcpStream>,
    address: &str,
    prefix: &str,
    page: Page<'_>,
) -> Result<Reply, String> {
    let mut line = String::new();
    let mut headers = Vec::new();
    {
        let mut head = (&mut *input).take(MAX_HEADERS);
        head.read_line(&mut line)
            .map_err(|error| error.to_string())?;
        loop {
            let mut field = String::new();
            head.read_line(&mut field)
                .map_err(|error| error.to_string())?;
            if field == "\r\n" {
                break;
            }
            let (name, value) = field
                .split_once(':')
                .ok_or("Malformed editor request header.")?;
            if headers
                .iter()
                .any(|(key, _): &(String, String)| key.eq_ignore_ascii_case(name))
            {
                return Err("Duplicate editor request header.".into());
            }
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let header = |name| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let mut request = line.split_whitespace();
    let method = request.next();
    let path = request
        .next()
        .and_then(|target| target.split('?').next())
        .and_then(|target| target.strip_prefix(prefix));
    let not_found = (
        "404 Not Found",
        "text/plain",
        (&b"Editor page not found."[..]).into(),
    );
    if request.next() != Some("HTTP/1.1")
        || request.next().is_some()
        || header("host") != Some(address)
    {
        return Ok(not_found);
    }
    let Page::Editor { config, uploads } = page else {
        let Page::Playback(frames) = page else {
            unreachable!()
        };
        if matches!((method, path), (Some("POST"), Some("frame")))
            && header("origin") == Some(format!("http://{address}").as_str())
        {
            let code = header("x-orbit-design").ok_or("Missing live background code.")?;
            let length = header("content-length")
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|length| (1..=1024 * 1024).contains(length))
                .ok_or("Invalid live background frame size.")?;
            if header("content-type") != Some("image/jpeg") || header("transfer-encoding").is_some()
            {
                return Err("The live background frame must be a fixed-length JPEG.".into());
            }
            return receive_live_frame(frames, code, input, length);
        }
        let Some(path) = path.filter(|_| method == Some("GET")) else {
            return Ok(not_found);
        };
        let resource = match path {
            "" => Some(("text/html; charset=utf-8", PLAYBACK_HTML)),
            "motion-player.js" => Some(("text/javascript", PLAYBACK_JS)),
            "lib/engine.js" | "lib/design.js" | "lib/looks.js" | "lib/shader.js" => asset(path),
            _ => None,
        };
        return Ok(resource.map_or(not_found, |(kind, bytes)| ("200 OK", kind, bytes.into())));
    };
    match (method, path) {
        (Some("GET"), Some("orbit-config.js")) => Ok((
            "200 OK",
            "text/javascript",
            config.as_bytes().to_vec().into(),
        )),
        (Some("GET"), Some(path)) => {
            Ok(asset(path).map_or(not_found, |(kind, bytes)| ("200 OK", kind, bytes.into())))
        }
        (Some("POST"), Some("save"))
            if header("origin") == Some(format!("http://{address}").as_str()) =>
        {
            if header("transfer-encoding").is_some() {
                return Err("Editor uploads require a fixed length.".into());
            }
            let kind = header("content-type").ok_or("Missing background format.")?;
            let max_length = if kind == "image/png" {
                1024 * 1024
            } else {
                MAX_VIDEO
            };
            let length = header("content-length")
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|length| (1..=max_length).contains(length))
                .ok_or("Background upload has an invalid size.")?;
            let code = header("x-orbit-design").ok_or("Missing background design.")?;
            validate_design(code)?;
            let title = header("x-orbit-title").ok_or("Missing background name.")?;
            let title = url::form_urlencoded::parse(format!("name={title}").as_bytes())
                .next()
                .and_then(|(_, value)| {
                    let title = value.trim();
                    (!title.is_empty()
                        && title.chars().count() <= 100
                        && !title.chars().any(char::is_control))
                    .then(|| title.to_owned())
                })
                .ok_or("Background names must contain 1 to 100 characters.")?;
            input
                .get_ref()
                .set_read_timeout(Some(UPLOAD_TIMEOUT))
                .map_err(|error| error.to_string())?;
            save_upload(input, kind, length, title, code.to_owned(), uploads)?;
            Ok((
                "200 OK",
                "text/plain",
                (&b"Saved in Orbit Content."[..]).into(),
            ))
        }
        _ => Ok(not_found),
    }
}

fn save_upload(
    input: &mut impl Read,
    kind: &str,
    length: u64,
    title: String,
    code: String,
    uploads: &Sender<Upload>,
) -> Result<(), String> {
    let file = match kind {
        "video/mp4" => "background.mp4",
        "video/webm" => "background.webm",
        "image/png" => "preview.png",
        _ => return Err("Unsupported background format.".into()),
    };
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join(Path::new(file));
    let mut output = std::fs::File::create(&path).map_err(|error| error.to_string())?;
    if std::io::copy(&mut input.take(length), &mut output).map_err(|error| error.to_string())?
        != length
    {
        return Err("Incomplete background upload.".into());
    }
    drop(output);
    let (reply, result) = mpsc::channel();
    uploads
        .send(Upload {
            _directory: directory,
            path,
            title,
            code,
            live: kind == "image/png",
            reply,
        })
        .map_err(|_| "The Orbit editor session has closed.")?;
    result
        .recv()
        .map_err(|_| "The Orbit editor session has closed.")?
}

#[derive(Default)]
struct LiveFrames(Mutex<HashMap<String, LivePage>>);

struct LivePage {
    used: Instant,
    frame: Option<Arc<image::DynamicImage>>,
}

struct PlaybackServer {
    url: String,
    frames: Arc<LiveFrames>,
}

fn receive_live_frame(
    frames: &LiveFrames,
    code: &str,
    input: &mut impl Read,
    length: u64,
) -> Result<Reply, String> {
    let gone = (
        "410 Gone",
        "text/plain",
        (&b"Live background is idle."[..]).into(),
    );
    {
        let mut pages = frames
            .0
            .lock()
            .map_err(|_| "Live frame cache is unavailable.")?;
        pages.retain(|_, page| page.used.elapsed() < LIVE_RETENTION);
        if !pages.contains_key(code) {
            return Ok(gone);
        }
    }
    let mut bytes = Vec::with_capacity(length as usize);
    if input
        .take(length)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())? as u64
        != length
    {
        return Err("Incomplete live background frame.".into());
    }
    let reader = || image::ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Jpeg);
    let (width, height) = reader()
        .into_dimensions()
        .map_err(|error| error.to_string())?;
    if width == 0 || height == 0 || width > LIVE_SIZE.0 || height > LIVE_SIZE.1 {
        return Err("Invalid live frame dimensions.".into());
    }
    let image = Arc::new(reader().decode().map_err(|error| error.to_string())?);
    let mut pages = frames
        .0
        .lock()
        .map_err(|_| "Live frame cache is unavailable.")?;
    let Some(page) = pages.get_mut(code) else {
        return Ok(gone);
    };
    page.frame = Some(image);
    Ok(("204 No Content", "text/plain", (&b""[..]).into()))
}

pub fn live_frame(code: &str) -> Result<Option<Arc<image::DynamicImage>>, String> {
    static SERVER: OnceLock<Result<PlaybackServer, String>> = OnceLock::new();
    if code.len() > 4096
        || code.is_empty()
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("Invalid live background code.".into());
    }
    let server = SERVER
        .get_or_init(start_playback_server)
        .as_ref()
        .map_err(Clone::clone)?;
    let frame = {
        let mut pages = server
            .frames
            .0
            .lock()
            .map_err(|_| "Live frame cache is unavailable.")?;
        pages.retain(|_, page| page.used.elapsed() < LIVE_RETENTION);
        let page = pages.entry(code.to_owned()).or_insert_with(|| LivePage {
            used: Instant::now(),
            frame: None,
        });
        page.used = Instant::now();
        page.frame.clone()
    };
    // Sharing a fixed viewport lets every output in this process reuse the running background.
    crate::web_capture::load(&format!("{}#{code}", server.url), LIVE_SIZE.0, LIVE_SIZE.1)?;
    Ok(frame)
}

fn start_playback_server() -> Result<PlaybackServer, String> {
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| error.to_string())?;
    let address = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .to_string();
    let prefix = format!("/{}/", Uuid::new_v4().simple());
    let url = format!("http://{address}{prefix}");
    let frames = Arc::new(LiveFrames::default());
    let worker_frames = frames.clone();
    thread::Builder::new()
        .name("orbit-motion-player".into())
        .spawn(move || {
            let active = AtomicUsize::new(0);
            thread::scope(|scope| {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { break };
                    if active.load(Ordering::Relaxed) < MAX_CONNECTIONS {
                        active.fetch_add(1, Ordering::Relaxed);
                        let (active, address, prefix, frames) =
                            (&active, &address, &prefix, worker_frames.as_ref());
                        scope.spawn(move || {
                            serve(stream, address, prefix, Page::Playback(frames));
                            active.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                }
            });
        })
        .map_err(|error| error.to_string())?;
    Ok(PlaybackServer { url, frames })
}

use super::{Action, Artwork, Error, Track};
use std::process::Command;

const COVER_LIMIT: u64 = 4 * 1024 * 1024;

pub(super) fn read_cover(raw: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() == "file" {
        let path = url.to_file_path().ok()?;
        let metadata = path.metadata().ok()?;
        if !metadata.is_file() || metadata.len() > COVER_LIMIT {
            return None;
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(COVER_LIMIT + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        return (bytes.len() as u64 <= COVER_LIMIT).then_some(bytes);
    }
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .max_redirects(0)
        .build()
        .new_agent();
    agent
        .get(url.as_str())
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(COVER_LIMIT)
        .read_to_vec()
        .ok()
}

#[cfg(target_os = "macos")]
pub(super) fn music_cover() -> Option<Vec<u8>> {
    // Source-form AppleScript serializes raw data as «data tdta...hex...».
    let script = r#"if application "Music" is running then
        tell application "Music" to return raw data of artwork 1 of current track
    end if"#;
    let output = Command::new("/usr/bin/osascript")
        .args(["-s", "s", "-e", script])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let hex = std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .strip_prefix("«data ")?
        .strip_suffix('»')?
        .get(4..)?;
    if hex.len() as u64 > COVER_LIMIT * 2 || !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

#[cfg(target_os = "linux")]
fn playerctl(args: &[&str]) -> Result<String, Error> {
    let output = Command::new("playerctl")
        .env("LC_MESSAGES", "C")
        .args(args)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::PlayerctlMissing
            } else {
                Error::Unavailable
            }
        })?;
    if !output.status.success() {
        if args.contains(&"--all-players")
            && String::from_utf8_lossy(&output.stderr).trim() == "No players found"
        {
            return Ok(String::new());
        }
        return Err(Error::Unavailable);
    }
    String::from_utf8(output.stdout).map_err(|_| Error::Unavailable)
}

#[cfg(target_os = "linux")]
pub fn session(
    request: Option<(String, Action)>,
    _: Option<(String, String, String)>,
) -> Result<Option<Track>, Error> {
    if let Some((source, action)) = request {
        let mut args = vec!["--player", &source];
        let position;
        match action.validate()? {
            Action::Previous => args.push("previous"),
            Action::Toggle => args.push("play-pause"),
            Action::Next => args.push("next"),
            Action::Seek(seconds) => {
                position = seconds.to_string();
                args.extend(["position", &position]);
            }
        };
        playerctl(&args).map_err(|_| Error::Rejected)?;
    }
    let format = concat!(
        "{{playerInstance}}\x1f{{status}}\x1f{{position}}\x1f",
        "{{mpris:length}}\x1f{{mpris:artUrl}}\x1f{{artist}}\x1f{{title}}"
    );
    let rows = playerctl(&["--all-players", "metadata", "--format", format])?;
    let mut paused = None;
    for row in rows.lines() {
        let fields = row.splitn(7, '\x1f').collect::<Vec<_>>();
        let [source, status, position, length, art, artist, title] = fields.as_slice() else {
            return Err(Error::Unavailable);
        };
        let playing = match *status {
            "Playing" => true,
            "Paused" => false,
            _ => continue,
        };
        let timeline = position
            .parse::<u64>()
            .ok()
            .zip(length.parse::<u64>().ok())
            .filter(|(_, l)| *l > 0)
            .map(|(p, l)| (p.min(l) as f64 / 1e6, l as f64 / 1e6));
        let track = Track {
            source: source.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            playing,
            timeline,
            previous: true,
            toggle: true,
            next: true,
            seekable: timeline.is_some(),
            artwork: (!art.is_empty()).then(|| Artwork::Url(art.to_string())),
        };
        if playing {
            return Ok(Some(track));
        }
        paused.get_or_insert(track);
    }
    Ok(paused)
}

#[cfg(target_os = "macos")]
pub fn session(
    request: Option<(String, Action)>,
    _: Option<(String, String, String)>,
) -> Result<Option<Track>, Error> {
    #[derive(serde::Deserialize)]
    struct Song {
        source: String,
        title: String,
        artist: String,
        playing: bool,
        position: f64,
        duration: f64,
        artwork: Option<String>,
    }
    let mut command = Command::new("/usr/bin/osascript");
    command.args(["-l", "JavaScript", "-e", include_str!("music.js")]);
    if let Some((source, action)) = request {
        command.arg(source);
        match action.validate()? {
            Action::Previous => command.arg("previousTrack"),
            Action::Toggle => command.arg("playpause"),
            Action::Next => command.arg("nextTrack"),
            Action::Seek(seconds) => command.arg("seek").arg(seconds.to_string()),
        };
    }
    let output = command.output().map_err(|_| Error::Unavailable)?;
    if !output.status.success() {
        return Err(Error::Unavailable);
    }
    let song: Option<Song> =
        serde_json::from_slice(&output.stdout).map_err(|_| Error::Unavailable)?;
    Ok(song.map(|s| Track {
        artwork: if s.source == "com.apple.Music" {
            Some(Artwork::Music)
        } else {
            s.artwork.map(Artwork::Url)
        },
        source: s.source,
        title: s.title,
        artist: s.artist,
        playing: s.playing,
        timeline: (s.duration > 0.).then(|| (s.position.clamp(0., s.duration), s.duration)),
        previous: true,
        toggle: true,
        next: true,
        seekable: s.duration > 0.,
    }))
}

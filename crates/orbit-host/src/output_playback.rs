use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

const MEDIA_LAYER: &str = "media";
const MUSIC_LAYER: &str = "music";

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaLoop {
    count: Option<u64>,
    seconds: Option<f64>,
    crossfade_seconds: Option<f64>,
}

impl MediaLoop {
    pub fn from_action(details: &Value) -> Result<Option<Self>, String> {
        let positive = |key| {
            details[key]
                .as_f64()
                .filter(|value| value.is_finite() && *value > 0.)
        };
        let playback = details["playback"].as_str().unwrap_or_default();
        let mut settings = Self::default();
        if playback == "PLAYBACK_BEHAVIOR_LOOP_FOR_COUNT" {
            settings.count = Some(
                details["timesToLoop"]
                    .as_u64()
                    .filter(|count| *count > 0)
                    .ok_or("Video play count must be a positive integer.")?,
            );
        }
        if playback == "PLAYBACK_BEHAVIOR_LOOP_FOR_TIME" {
            settings.seconds =
                Some(positive("loopTime").ok_or("Video loop time must be positive.")?);
        }
        if details["softLoop"] == true {
            settings.crossfade_seconds =
                Some(positive("softLoopDuration").ok_or("Soft loop duration must be positive.")?);
        }
        Ok((settings != Self::default()).then_some(settings))
    }

    pub fn apply_to(self, transport: Option<Value>) -> Value {
        let mut transport = transport.unwrap_or_else(default_media_transport);
        if let Some(fields) = transport.as_object_mut() {
            fields.insert("loopOptions".into(), json!(self));
        }
        transport
    }
}

/// Actions without their own transport use the source trim and rate, but own their loop settings.
pub fn media_action_transport(transport: Option<&Value>, asset: &Value) -> Option<Value> {
    if let Some(transport) = transport {
        return Some(transport.clone());
    }
    let mut transport = asset.get("mediaTransport")?.clone();
    transport.as_object_mut()?.remove("loopOptions");
    Some(transport)
}

pub fn media_action_playback(details: &Value) -> Result<(&str, &str), String> {
    let playback = match details.get("backgroundPlayback") {
        None => "stop",
        Some(value) => value
            .as_str()
            .filter(|mode| matches!(*mode, "stop" | "loop"))
            .ok_or("Invalid media action playback.")?,
    };
    let end = match details.get("backgroundEndBehavior") {
        None => "hold",
        Some(value) => value
            .as_str()
            .filter(|mode| {
                matches!(
                    *mode,
                    "hold" | "black" | "clear" | "fade-black" | "fade-clear"
                )
            })
            .ok_or("Invalid media action end behavior.")?,
    };
    if let Some(transport) = details.get("mediaTransport") {
        validate_media_transport(transport)?;
    }
    Ok((playback, end))
}

pub fn prop_video_playback(asset: &Value) -> Result<Value, String> {
    let options = asset["mediaTransport"].get("loopOptions").map_or_else(
        || Ok(MediaLoop::default()),
        |options| {
            serde_json::from_value::<MediaLoop>(options.clone()).map_err(|error| error.to_string())
        },
    )?;
    let playback = match asset.get("backgroundPlayback") {
        None | Some(Value::Null) => "stop",
        Some(value) => value
            .as_str()
            .ok_or("Video playback behavior must be a string.")?,
    };
    let playback = match (playback, options.count, options.seconds) {
        ("stop", _, _) => "PLAYBACK_BEHAVIOR_STOP",
        ("loop", Some(_), None) => "PLAYBACK_BEHAVIOR_LOOP_FOR_COUNT",
        ("loop", None, Some(_)) => "PLAYBACK_BEHAVIOR_LOOP_FOR_TIME",
        ("loop", None, None) => "PLAYBACK_BEHAVIOR_LOOP",
        _ => return Err("Invalid media bin video playback behavior.".into()),
    };
    let end = match asset.get("backgroundEndBehavior") {
        None | Some(Value::Null) => Some("hold"),
        Some(value) => value.as_str(),
    };
    let end = match end {
        Some("hold") => "END_BEHAVIOR_STOP",
        Some("black") => "END_BEHAVIOR_STOP_ON_BLACK",
        Some("clear") => "END_BEHAVIOR_STOP_ON_CLEAR",
        Some("fade-black") => "END_BEHAVIOR_FADE_TO_BLACK",
        Some("fade-clear") => "END_BEHAVIOR_FADE_TO_CLEAR",
        _ => return Err("Invalid media bin video end behavior.".into()),
    };
    let mut details = json!({
        "playback": playback,
        "endBehavior": end,
        "softLoop": options.crossfade_seconds.is_some(),
    });
    if let Some(count) = options.count {
        details["timesToLoop"] = json!(count);
    }
    if let Some(seconds) = options.seconds {
        details["loopTime"] = json!(seconds);
    }
    if let Some(seconds) = options.crossfade_seconds {
        details["softLoopDuration"] = json!(seconds);
    }
    MediaLoop::from_action(&details)?;
    Ok(details)
}

pub fn default_media_transport() -> Value {
    json!({"inSeconds":0,"outSeconds":null,"rate":1,"delaySeconds":0,"retrigger":"restart"})
}

pub fn validate_media_transport(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or("Media transport must be an object.")?;
    let number = |key: &str| -> Result<f64, String> {
        object
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .ok_or_else(|| format!("Media transport {key} must be a finite number."))
    };
    let start = number("inSeconds")?;
    let delay = number("delaySeconds")?;
    let rate = number("rate")?;
    if start < 0.0 || delay < 0.0 || !(0.1..=4.0).contains(&rate) {
        return Err(
            "Media transport requires non-negative in/delay and rate between 0.1 and 4."
                .to_string(),
        );
    }
    if object.get("outSeconds") != Some(&Value::Null) && number("outSeconds")? <= start {
        return Err("Media transport out point must be after its in point.".to_string());
    }
    if !matches!(
        object.get("retrigger").and_then(Value::as_str),
        Some("restart" | "continue" | "automatic")
    ) {
        return Err(
            "Media transport retrigger must be restart, continue or automatic.".to_string(),
        );
    }
    if let Some(options) = object.get("loopOptions") {
        let options: MediaLoop =
            serde_json::from_value(options.clone()).map_err(|error| error.to_string())?;
        if options.count == Some(0)
            || (options.count.is_some() && options.seconds.is_some())
            || [options.seconds, options.crossfade_seconds]
                .into_iter()
                .flatten()
                .any(|seconds| !seconds.is_finite() || seconds <= 0.)
        {
            return Err("Video loop options require positive values and one limit.".into());
        }
    }
    Ok(())
}

pub fn validate_media_transport_duration(
    start: f64,
    end: Option<f64>,
    duration: f64,
) -> Result<(), String> {
    // Imported trim points and FFprobe stream durations can round the same endpoint differently.
    const END_ROUNDING_SECONDS: f64 = 0.001;
    if start >= duration || end.is_some_and(|end| end > duration + END_ROUNDING_SECONDS) {
        return Err("Media transport trim points exceed the decoded source duration.".to_string());
    }
    Ok(())
}

const DEFAULT_AUDIO_DEVICE_CHANNELS: i64 = 2;
const MAX_AUDIO_DEVICE_CHANNELS: i64 = 16;
const LOGICAL_AUDIO_CHANNELS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackLayer {
    Media,
    Music,
}

impl PlaybackLayer {
    pub fn from_value(value: Option<&Value>) -> Self {
        if value.and_then(Value::as_str) == Some(MUSIC_LAYER) {
            Self::Music
        } else {
            Self::Media
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Media => MEDIA_LAYER,
            Self::Music => MUSIC_LAYER,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Ended,
}

impl PlaybackStatus {
    fn from_value(value: Option<&Value>, default: Self) -> Self {
        match value.and_then(Value::as_str) {
            Some("paused") => Self::Paused,
            Some("ended") => Self::Ended,
            Some("playing") => Self::Playing,
            _ => default,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Ended => "ended",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackAction {
    Toggle,
    Play,
    Pause,
    Forward,
    Backward,
    Seek,
}

impl PlaybackAction {
    fn from_value(value: Option<&Value>) -> Self {
        match value.and_then(Value::as_str) {
            Some("play") => Self::Play,
            Some("pause") => Self::Pause,
            Some("forward") => Self::Forward,
            Some("backward") => Self::Backward,
            Some("seek") => Self::Seek,
            _ => Self::Toggle,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Forward => "forward",
            Self::Backward => "backward",
            Self::Seek => "seek",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaybackCommand {
    pub layer: PlaybackLayer,
    pub action: PlaybackAction,
    pub position: f64,
}

impl PlaybackCommand {
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let command = value
            .as_object()
            .ok_or_else(|| "Playback command must be an object.".to_string())?;
        let position = command
            .get("position")
            .and_then(json_number)
            .filter(|value| value.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        Ok(Self {
            layer: PlaybackLayer::from_value(command.get("layer")),
            action: PlaybackAction::from_value(command.get("action")),
            position,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackSnapshot {
    pub selection_id: Option<Value>,
    pub status: PlaybackStatus,
    pub current_time: f64,
    pub duration: Option<f64>,
    pub clock_revision: u64,
    pub loop_iteration: u64,
    pub loop_video_input: bool,
    pub rate: f64,
    pub shuttle: bool,
    pub deck_stopped: bool,
    pub in_seconds: f64,
    pub delayed: bool,
    pub prepared_start: bool,
    pub seek_start: Option<f64>,
    pub out_seconds: Option<f64>,
    pub error: Option<String>,
    ended_seconds: Option<f64>,
    soft_loop: Option<Value>,
    will_loop: bool,
    loop_limit_reached: bool,
}

impl PlaybackSnapshot {
    pub fn to_value(&self, captured_at_ms: u64) -> Value {
        let mut value = Map::new();
        if let Some(selection_id) = &self.selection_id {
            value.insert("selectionId".to_string(), selection_id.clone());
        }
        value.insert("status".to_string(), json!(self.status.as_str()));
        value.insert("currentTime".to_string(), json!(self.current_time));
        value.insert(
            "duration".to_string(),
            self.duration
                .map_or(Value::Null, |duration| json!(duration)),
        );
        value.insert("capturedAt".to_string(), json!(captured_at_ms));
        value.insert("clockRevision".to_string(), json!(self.clock_revision));
        value.insert("loopIteration".to_string(), json!(self.loop_iteration));
        if self.loop_video_input {
            value.insert("loop".to_string(), json!(true));
        }
        value.insert("rate".to_string(), json!(self.rate));
        value.insert("shuttle".to_string(), json!(self.shuttle));
        value.insert("deckStopped".to_string(), json!(self.deck_stopped));
        value.insert("inSeconds".to_string(), json!(self.in_seconds));
        value.insert("delayed".to_string(), json!(self.delayed));
        value.insert("preparedStart".to_string(), json!(self.prepared_start));
        if let Some(start) = self.seek_start {
            value.insert("seekStart".to_string(), json!(start));
        }
        value.insert("outSeconds".to_string(), json!(self.out_seconds));
        value.insert("error".to_string(), json!(self.error));
        if let Some(soft_loop) = &self.soft_loop {
            value.insert("softLoop".into(), soft_loop.clone());
        }
        if let Some(seconds) = self.ended_seconds {
            value.insert("endedSeconds".into(), json!(seconds));
        }
        if self.will_loop {
            value.insert("willLoop".into(), json!(true));
        }
        if self.loop_limit_reached {
            value.insert("loopLimitReached".into(), json!(true));
        }
        Value::Object(value)
    }

    fn into_control_payload(self, command: PlaybackCommand, captured_at_ms: u64) -> Value {
        let mut value = self
            .to_value(captured_at_ms)
            .as_object()
            .cloned()
            .unwrap_or_default();
        value.insert("layer".to_string(), json!(command.layer.as_str()));
        value.insert("action".to_string(), json!(command.action.as_str()));
        value.insert("position".to_string(), json!(command.position));
        Value::Object(value)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PlaybackTrack {
    identity: String,
    selection_id: Option<Value>,
    duration: Option<f64>,
    position: f64,
    status: PlaybackStatus,
    looping: bool,
    video: bool,
    loop_from_start: bool,
    anchor: Instant,
    last_program_sample: Option<u64>,
    clock_revision: u64,
    loop_iteration: u64,
    in_seconds: f64,
    out_seconds: Option<f64>,
    rate: f64,
    shuttle: bool,
    deck_stopped: bool,
    delay_remaining: f64,
    prepared_start: bool,
    seek_start: Option<f64>,
    error: Option<String>,
    loop_options: Option<MediaLoop>,
    loop_time_remaining: Option<f64>,
    ended_at: Option<Instant>,
}

impl PlaybackTrack {
    pub(crate) fn for_video_fill(looping: bool, options: Option<MediaLoop>, now: Instant) -> Self {
        let mut track = Self::new(
            String::new(),
            None,
            None,
            0.,
            PlaybackStatus::Playing,
            looping,
            now,
        );
        track.video = true;
        track.loop_from_start = true;
        track.prepared_start = false;
        track.loop_options = options;
        track.reset_repeats();
        track
    }

    pub(crate) fn sample_video_fill(
        &mut self,
        duration: Option<f64>,
        now: Instant,
    ) -> PlaybackSnapshot {
        if self.duration.is_none() {
            self.duration = normalize_duration(duration);
        }
        self.snapshot_at(now)
    }
    fn new(
        identity: String,
        selection_id: Option<Value>,
        duration: Option<f64>,
        position: f64,
        status: PlaybackStatus,
        looping: bool,
        now: Instant,
    ) -> Self {
        let duration = normalize_duration(duration);
        let position = clamp_position(position, duration);
        let status = if status == PlaybackStatus::Ended {
            PlaybackStatus::Ended
        } else if duration.is_some_and(|duration| position >= duration) {
            if looping {
                PlaybackStatus::Playing
            } else {
                PlaybackStatus::Ended
            }
        } else {
            status
        };
        Self {
            identity,
            selection_id,
            duration,
            position: if status == PlaybackStatus::Ended {
                duration.unwrap_or(position)
            } else if looping && duration.is_some_and(|duration| position >= duration) {
                0.0
            } else {
                position
            },
            status,
            looping,
            video: false,
            loop_from_start: false,
            anchor: now,
            last_program_sample: None,
            clock_revision: 1,
            loop_iteration: 0,
            in_seconds: 0.0,
            out_seconds: None,
            rate: 1.0,
            shuttle: false,
            deck_stopped: false,
            delay_remaining: 0.0,
            prepared_start: position == 0.0,
            seek_start: None,
            error: None,
            loop_options: None,
            loop_time_remaining: None,
            ended_at: None,
        }
    }

    fn snapshot_at(&mut self, now: Instant) -> PlaybackSnapshot {
        self.advance_to(now);
        // Seeking back from the end keeps the ended status but shows the picture at that position.
        let at_end = self.status == PlaybackStatus::Ended
            && (self.loop_time_remaining == Some(0.0)
                || self
                    .out_seconds
                    .or(self.duration)
                    .is_some_and(|end| self.position >= end));
        self.ended_at = at_end.then(|| self.ended_at.unwrap_or(now));
        PlaybackSnapshot {
            selection_id: self.selection_id.clone(),
            status: self.status,
            current_time: self.position,
            duration: self.duration,
            clock_revision: self.clock_revision,
            loop_iteration: self.loop_iteration,
            loop_video_input: self.loops_in_video_decoder(),
            rate: self.rate,
            shuttle: self.shuttle,
            deck_stopped: self.deck_stopped,
            in_seconds: self.in_seconds,
            delayed: self.delay_remaining > 0.0,
            prepared_start: self.prepared_start,
            seek_start: self.seek_start,
            out_seconds: self.out_seconds,
            error: self.error.clone(),
            ended_seconds: self
                .ended_at
                .map(|ended| now.saturating_duration_since(ended).as_secs_f64()),
            soft_loop: self.soft_loop_frame(),
            will_loop: self.video && self.can_repeat(),
            loop_limit_reached: self.loop_time_remaining == Some(0.0),
        }
    }

    fn validate_and_clamp_trim(&mut self, duration: f64) -> Result<(), String> {
        validate_media_transport_duration(self.in_seconds, self.out_seconds, duration)?;
        self.out_seconds = self.out_seconds.map(|end| end.min(duration));
        Ok(())
    }

    fn loops_in_video_decoder(&self) -> bool {
        self.video
            && self.looping
            && self.loop_from_start
            && !self.shuttle
            && self.rate > 0.0
            && self.in_seconds == 0.0
            && self.out_seconds.is_none()
            && self.loop_options.is_none()
    }

    fn repeats_left(&self) -> u64 {
        self.loop_options
            .as_ref()
            .and_then(|options| options.count)
            .map_or(u64::MAX, |count| {
                count.saturating_sub(1).saturating_sub(self.loop_iteration)
            })
    }

    fn can_repeat(&self) -> bool {
        self.looping
            && !self.shuttle
            && self.repeats_left() > 0
            && self.status != PlaybackStatus::Ended
            && self.loop_time_remaining != Some(0.0)
    }

    fn crossfade(&self, end: f64) -> f64 {
        self.loop_options
            .as_ref()
            .and_then(|options| options.crossfade_seconds)
            .map_or(0.0, |seconds| seconds.min((end - self.in_seconds) / 2.))
    }

    fn soft_loop_frame(&self) -> Option<Value> {
        if !self.can_repeat() || self.rate <= 0. {
            return None;
        }
        let end = self.out_seconds.or(self.duration)?;
        let duration = self.crossfade(end);
        if duration <= 0.
            || self
                .loop_time_remaining
                .is_some_and(|remaining| remaining * self.rate < end - self.position)
        {
            return None;
        }
        let elapsed = (self.position - (end - duration)).clamp(0., duration);
        Some(json!({"time": self.in_seconds + elapsed, "progress": elapsed / duration}))
    }

    fn reset_repeats(&mut self) {
        self.loop_iteration = 0;
        self.loop_time_remaining = self
            .loop_options
            .as_ref()
            .and_then(|options| options.seconds);
    }

    fn restart_decoder(&mut self, from_start: bool) {
        self.clock_revision = self.clock_revision.saturating_add(1);
        self.loop_from_start = from_start;
        self.seek_start = None;
    }

    fn advance_to(&mut self, now: Instant) {
        if self.status != PlaybackStatus::Playing {
            self.anchor = now;
            return;
        }
        let elapsed = now.saturating_duration_since(self.anchor).as_secs_f64();
        if elapsed <= 0.0 {
            return;
        }
        let mut playback_elapsed = (elapsed - self.delay_remaining).max(0.0);
        self.delay_remaining = (self.delay_remaining - elapsed).max(0.0);
        if self.looping && !self.shuttle {
            if let Some(remaining) = &mut self.loop_time_remaining {
                playback_elapsed = playback_elapsed.min(*remaining);
                *remaining = (*remaining - playback_elapsed).max(0.);
            }
        }
        let next = self.position + playback_elapsed * self.rate;
        if self.rate < 0.0 && next <= self.in_seconds {
            self.position = self.in_seconds;
            self.status = PlaybackStatus::Paused;
            self.anchor = now;
            return;
        }
        match self.out_seconds.or(self.duration) {
            Some(duration) if self.looping && !self.shuttle && duration > self.in_seconds => {
                let length = duration - self.in_seconds;
                let stride = length - self.crossfade(duration);
                self.position = next;
                if next >= duration {
                    let crossings = (((next - duration) / stride).floor() as u64)
                        .saturating_add(1)
                        .min(self.repeats_left());
                    self.position = next - crossings as f64 * stride;
                    if crossings > 0 {
                        self.prepared_start = false;
                        self.loop_iteration = self.loop_iteration.saturating_add(crossings);
                        if !self.loops_in_video_decoder() {
                            self.restart_decoder(true);
                        }
                    }
                    if self.position >= duration {
                        self.position = duration;
                        self.status = PlaybackStatus::Ended;
                    }
                }
                self.anchor = now;
            }
            Some(duration) if next >= duration => {
                self.position = duration;
                self.status = PlaybackStatus::Ended;
                self.anchor = now;
            }
            Some(_) | None => {
                self.position = next;
                self.anchor = now;
            }
        }
        if self.loop_time_remaining == Some(0.0) {
            self.status = PlaybackStatus::Ended;
        }
    }

    fn apply(&mut self, command: PlaybackCommand, now: Instant) -> bool {
        if self.error.is_some() {
            return false;
        }
        self.advance_to(now);
        let previous = (
            self.position,
            self.status,
            self.rate,
            self.shuttle,
            self.deck_stopped,
        );
        match command.action {
            PlaybackAction::Toggle => {
                if self.status == PlaybackStatus::Playing {
                    self.status = PlaybackStatus::Paused;
                } else {
                    if self.status == PlaybackStatus::Ended {
                        self.position = self.in_seconds;
                        self.prepared_start = true;
                        self.reset_repeats();
                    }
                    self.status = PlaybackStatus::Playing;
                    self.deck_stopped = false;
                    if self.shuttle {
                        self.rate = 1.0;
                        self.shuttle = false;
                    }
                }
            }
            PlaybackAction::Play => {
                self.deck_stopped = false;
                if self.shuttle {
                    self.rate = 1.0;
                    self.shuttle = false;
                }
                if self.status == PlaybackStatus::Ended {
                    self.position = self.in_seconds;
                    self.prepared_start = true;
                    self.reset_repeats();
                }
                self.status = PlaybackStatus::Playing;
            }
            PlaybackAction::Pause => {
                self.deck_stopped = false;
                if self.status != PlaybackStatus::Ended {
                    self.status = PlaybackStatus::Paused;
                }
            }
            PlaybackAction::Seek => {
                self.prepared_start = false;
                if let Some(duration) = self.out_seconds.or(self.duration) {
                    self.delay_remaining = 0.0;
                    self.position =
                        self.in_seconds + (duration - self.in_seconds) * command.position;
                    self.status = if command.position >= 1.0 && !self.looping {
                        PlaybackStatus::Ended
                    } else {
                        self.status
                    };
                }
            }
            PlaybackAction::Forward | PlaybackAction::Backward => {
                self.prepared_start = false;
                if let Some(duration) = self.out_seconds.or(self.duration) {
                    let delta = if command.action == PlaybackAction::Backward {
                        -10.0
                    } else {
                        10.0
                    };
                    self.position =
                        clamp_position(self.position + delta, Some(duration)).max(self.in_seconds);
                    if self.looping && self.position >= duration {
                        self.position = self.in_seconds;
                    } else if !self.looping && self.position >= duration {
                        self.status = PlaybackStatus::Ended;
                    }
                }
            }
        }
        self.anchor = now;
        let changed = previous
            != (
                self.position,
                self.status,
                self.rate,
                self.shuttle,
                self.deck_stopped,
            );
        // Pausing and resuming share the same decoder while the position is continuous.
        // A seek, shuttle change, or restart after ending still invalidates queued frames.
        if self.position != previous.0 || self.rate != previous.2 || self.shuttle != previous.3 {
            self.restart_decoder(self.position == 0.0);
            if self.video && command.action == PlaybackAction::Seek {
                self.seek_start = Some(self.position);
            }
        }
        changed
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackCommandOutcome {
    pub payload: Value,
    pub changed: bool,
}

#[derive(Clone, Debug, Default)]
struct SourcePlayback {
    media: Option<PlaybackTrack>,
    music: Option<PlaybackTrack>,
    announcement: Option<PlaybackTrack>,
    picture: Option<DelayedPicture>,
    scroll_visual_key: Option<String>,
    scroll_sequence: u64,
    scroll_content_key: String,
}

impl SourcePlayback {
    fn track_mut(&mut self, layer: PlaybackLayer) -> Option<&mut PlaybackTrack> {
        match layer {
            PlaybackLayer::Media => self.media.as_mut(),
            PlaybackLayer::Music => self.music.as_mut(),
        }
    }
}

/// A sample of the program clock, taken before the acknowledgement crosses the process link.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VideoClock {
    source: String,
    announcement: bool,
    identity: String,
    position: f64,
    rate: f64,
    playing: bool,
    iteration: u64,
    delay: f64,
    remaining: Option<f64>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProgramClocks {
    captured_at: u64,
    tracks: Vec<VideoClock>,
}

/// Rust-owned playback clocks for native output sources.
///
/// Native output audio, video, and NDI consume these canonical snapshots; no
/// renderer playback clock or media-element graph participates in output.
#[derive(Debug, Default)]
pub struct PlaybackRegistry {
    sources: HashMap<String, SourcePlayback>,
    /// The clocks on air while the output is frozen; `sources` then follow the preview.
    held: Option<HashMap<String, SourcePlayback>>,
}

impl PlaybackRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn hold(&mut self) {
        self.held = Some(self.sources.clone());
    }

    pub(crate) fn release(&mut self) {
        self.held = None;
    }

    /// Returns the preview clocks to those on air.
    pub(crate) fn reset_to_held(&mut self) {
        if let Some(held) = &self.held {
            self.sources = held.clone();
        }
    }

    /// Whether the preview plays the same media at the same time as the frozen program.
    pub(crate) fn preview_follows_held(&self, source_id: &str, now: Instant) -> bool {
        let Some(held) = &self.held else {
            return true;
        };
        let (preview, held) = (self.sources.get(source_id), held.get(source_id));
        [
            |source: &SourcePlayback| source.media.clone(),
            |source: &SourcePlayback| source.announcement.clone(),
        ]
        .into_iter()
        .all(
            |track| match (preview.and_then(track), held.and_then(track)) {
                (None, None) => true,
                (Some(mut preview), Some(mut held)) => {
                    preview.advance_to(now);
                    held.advance_to(now);
                    preview.identity == held.identity
                        && preview.status == held.status
                        && (preview.position - held.position).abs() < 0.25
                }
                _ => false,
            },
        )
    }

    /// `canonical_content` with the clocks on air, also while the output is frozen.
    pub(crate) fn program_content(
        &mut self,
        source_id: &str,
        content: &Value,
        now: Instant,
    ) -> Value {
        let Some(held) = self.held.take() else {
            return self.canonical_content(source_id, content, now);
        };
        let preview = std::mem::replace(&mut self.sources, held);
        let value = self.canonical_content(source_id, content, now);
        self.held = Some(std::mem::replace(&mut self.sources, preview));
        value
    }

    pub(crate) fn program_clocks(&self) -> Result<Value, String> {
        let now = Instant::now();
        let captured_at = unix_time_millis();
        let mut tracks = Vec::new();
        for (id, source) in &self.sources {
            for (announcement, track) in [(false, &source.media), (true, &source.announcement)] {
                let Some(mut track) = track.clone() else {
                    continue;
                };
                track.advance_to(now);
                if track.status == PlaybackStatus::Ended {
                    continue;
                }
                tracks.push(VideoClock {
                    source: id.clone(),
                    announcement,
                    identity: track.identity,
                    position: track.position,
                    rate: track.rate,
                    playing: track.status == PlaybackStatus::Playing,
                    iteration: track.loop_iteration,
                    delay: track.delay_remaining,
                    remaining: track.loop_time_remaining,
                });
            }
        }
        serde_json::to_value(ProgramClocks {
            captured_at,
            tracks,
        })
        .map_err(|error| error.to_string())
    }

    pub(crate) fn align_preview(&mut self, clocks: Value) -> Result<(), String> {
        let clocks: ProgramClocks =
            serde_json::from_value(clocks).map_err(|error| error.to_string())?;
        if clocks.tracks.iter().any(|sample| {
            sample.source.is_empty()
                || sample.identity.is_empty()
                || sample.position < 0.
                || sample.delay < 0.
                || sample.remaining.is_some_and(|time| time < 0.)
        }) {
            return Err("Invalid program video clock.".into());
        }
        let now = Instant::now();
        let age = Duration::from_millis(
            unix_time_millis()
                .checked_sub(clocks.captured_at)
                .ok_or("Program clock is in the future.")?,
        );
        let anchor = now
            .checked_sub(age)
            .ok_or("Invalid program clock timestamp.")?;
        for sample in clocks.tracks {
            let Some(source) = self.sources.get_mut(&sample.source) else {
                continue;
            };
            let Some(track) = (if sample.announcement {
                &mut source.announcement
            } else {
                &mut source.media
            }) else {
                continue;
            };
            // A transport command can race a scene acknowledgement. Never apply it to a different take.
            if track
                .last_program_sample
                .is_some_and(|last| last > clocks.captured_at)
                || track.identity != sample.identity
                || track.rate != sample.rate
                || (track.status == PlaybackStatus::Playing) != sample.playing
                || track.status == PlaybackStatus::Ended
            {
                continue;
            }
            track.last_program_sample = Some(clocks.captured_at);
            let previous_iteration = track.loop_iteration;
            let previous_revision = track.clock_revision;
            track.anchor = anchor;
            track.position = sample.position;
            track.loop_iteration = sample.iteration;
            track.delay_remaining = sample.delay;
            track.loop_time_remaining = sample.remaining;
            track.advance_to(now);
            if previous_iteration != track.loop_iteration
                && previous_revision == track.clock_revision
                && !track.loops_in_video_decoder()
            {
                track.restart_decoder(true);
            }
        }
        Ok(())
    }

    /// Synchronize a newly received output payload. Existing tracks retain
    /// their Rust clock; a changed media identity starts a fresh track from
    /// the payload's initial state.
    pub fn sync_content(&mut self, source_id: &str, content: &Value, now: Instant) -> Value {
        {
            let source = self.sources.entry(source_id.to_string()).or_default();
            sync_media_track(&mut source.media, content, now);
            sync_music_track(source, content, now);
            if let Some(identity) = picture_identity(content) {
                // A picture that a look hides and shows again does not wait a second time.
                if source
                    .picture
                    .as_ref()
                    .is_none_or(|(taken, _)| *taken != identity)
                {
                    let visible_at = content["backgroundImageDelaySeconds"]
                        .as_f64()
                        .map(|delay| unix_time_millis().saturating_add((delay * 1000.) as u64));
                    source.picture = Some((identity, visible_at));
                }
            }
            sync_media_track(
                &mut source.announcement,
                &content["announcementOverlay"],
                now,
            );
        }
        self.canonical_content(source_id, content, now)
    }

    /// Return a payload with the current Rust-owned snapshots applied.
    pub fn canonical_content(&mut self, source_id: &str, content: &Value, now: Instant) -> Value {
        let mut value = content.as_object().cloned().unwrap_or_default();
        if let Some(audio_settings) = value.get("audioSettings") {
            value.insert(
                "audioSettings".to_string(),
                normalize_audio_settings_value(audio_settings),
            );
        }
        let visual_key = scroll_content_key_for_value(&Value::Object(value.clone()));
        let source = self.sources.entry(source_id.to_string()).or_default();
        if source.scroll_visual_key.as_deref() != Some(visual_key.as_str()) {
            source.scroll_sequence = source.scroll_sequence.saturating_add(1);
            source.scroll_visual_key = Some(visual_key.clone());
            source.scroll_content_key =
                format!("{source_id}:{}:{visual_key}", source.scroll_sequence);
        }
        value.insert(
            "scrollContentKey".to_string(),
            json!(source.scroll_content_key),
        );
        if let Some((_, Some(visible_at))) = source
            .picture
            .as_ref()
            .filter(|(taken, _)| picture_identity(content).as_ref() == Some(taken))
        {
            value.insert("backgroundVisibleAtMs".into(), json!(visible_at));
        }
        let captured_at = unix_time_millis();
        sync_decoded_video_duration(source.media.as_mut(), content, now);
        sync_decoded_video_duration(
            source.announcement.as_mut(),
            &content["announcementOverlay"],
            now,
        );
        let media_snapshot = source.media.as_mut().map(|track| track.snapshot_at(now));
        let music_snapshot = source.music.as_mut().map(|track| track.snapshot_at(now));
        if let Some(overlay) = value
            .get_mut("announcementOverlay")
            .and_then(Value::as_object_mut)
        {
            overlay.insert(
                "backgroundPlaybackState".into(),
                source.announcement.as_mut().map_or(Value::Null, |track| {
                    track.snapshot_at(now).to_value(captured_at)
                }),
            );
        }
        value.insert(
            "backgroundPlaybackState".to_string(),
            media_snapshot
                .as_ref()
                .map_or(Value::Null, |snapshot| snapshot.to_value(captured_at)),
        );
        value.insert(
            "backgroundPlaybackError".to_string(),
            json!(media_snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.error.clone())),
        );
        value.insert(
            "musicPlaybackState".to_string(),
            music_snapshot
                .as_ref()
                .map_or(Value::Null, |snapshot| snapshot.to_value(captured_at)),
        );

        let mut transport = value
            .remove("transportPlaybackPaused")
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        if let Some(snapshot) = media_snapshot {
            transport.insert(
                MEDIA_LAYER.to_string(),
                json!(snapshot.status != PlaybackStatus::Playing),
            );
        }
        if let Some(snapshot) = music_snapshot {
            transport.insert(
                MUSIC_LAYER.to_string(),
                json!(snapshot.status != PlaybackStatus::Playing),
            );
        }
        value.insert(
            "transportPlaybackPaused".to_string(),
            Value::Object(transport),
        );
        if let Some(videos) = value
            .get_mut("linkedTextContext")
            .and_then(|context| context.get_mut("videoCountdowns"))
            .and_then(Value::as_object_mut)
        {
            for video in videos.values_mut().filter_map(Value::as_object_mut) {
                if let Some(track) =
                    self.sources
                        .values_mut()
                        .flat_map(|source| [&mut source.media, &mut source.announcement])
                        .filter_map(Option::as_mut)
                        .find(|track| {
                            track.selection_id.as_ref().is_some_and(|id| {
                                !id.is_null() && Some(id) == video.get("selectionId")
                            })
                        })
                {
                    video.extend(
                        track
                            .snapshot_at(now)
                            .to_value(captured_at)
                            .as_object()
                            .unwrap()
                            .clone(),
                    );
                    video.insert("looping".into(), json!(track.looping));
                }
            }
        }
        let audio_selection = value
            .get("audioSelectionId")
            .filter(|id| !id.is_null())
            .cloned();
        if let (Some(selection), Some(context)) = (
            audio_selection,
            value
                .get_mut("linkedTextContext")
                .and_then(Value::as_object_mut),
        ) {
            if let Some(track) = self
                .sources
                .values_mut()
                .filter_map(|source| source.music.as_mut())
                .find(|track| track.selection_id.as_ref() == Some(&selection))
            {
                let mut audio = track.snapshot_at(now).to_value(captured_at);
                audio["looping"] = serde_json::json!(track.looping);
                context.insert("audioCountdown".into(), audio);
            }
        }
        Value::Object(value)
    }

    pub fn apply_command(
        &mut self,
        source_id: &str,
        command: PlaybackCommand,
        now: Instant,
    ) -> Option<PlaybackCommandOutcome> {
        let source = self.sources.get_mut(source_id)?;
        let track = source.track_mut(command.layer)?;
        let changed = track.apply(command, now);
        let snapshot = track.snapshot_at(now);
        Some(PlaybackCommandOutcome {
            payload: snapshot.into_control_payload(command, unix_time_millis()),
            changed,
        })
    }

    pub(crate) fn apply_announcement_command(
        &mut self,
        source_id: &str,
        selection_id: &Value,
        command: PlaybackCommand,
        now: Instant,
    ) -> Option<PlaybackCommandOutcome> {
        let source = self.sources.get_mut(source_id)?;
        let track = [&mut source.announcement, &mut source.media]
            .into_iter()
            .filter_map(Option::as_mut)
            .find(|track| track.selection_id.as_ref() == Some(selection_id))?;
        let changed = track.apply(command, now);
        Some(PlaybackCommandOutcome {
            payload: track
                .snapshot_at(now)
                .into_control_payload(command, unix_time_millis()),
            changed,
        })
    }

    pub(crate) fn set_announcement_duration(
        &mut self,
        source_id: &str,
        duration: f64,
        now: Instant,
    ) {
        if let Some(track) = self
            .sources
            .get_mut(source_id)
            .and_then(|source| source.announcement.as_mut())
        {
            set_track_duration(track, duration, now);
        }
    }

    pub fn is_paused(
        &mut self,
        source_id: &str,
        layer: PlaybackLayer,
        now: Instant,
    ) -> Option<bool> {
        self.sources
            .get_mut(source_id)
            .and_then(|source| source.track_mut(layer))
            .map(|track| track.snapshot_at(now).status != PlaybackStatus::Playing)
    }

    /// How long ago the media layer of this source reached its end.
    pub(crate) fn media_ended_seconds(&mut self, source_id: &str, now: Instant) -> Option<f64> {
        let track = self.sources.get_mut(source_id)?.media.as_mut()?;
        track.snapshot_at(now).ended_seconds
    }

    /// Attach a duration discovered by the native decoder to an existing
    /// clock track. Music payloads intentionally do not carry browser
    /// metadata, so this is filled in after Rust opens the local file.
    pub fn set_duration(
        &mut self,
        source_id: &str,
        layer: PlaybackLayer,
        duration: f64,
        now: Instant,
    ) {
        let Some(track) = self
            .sources
            .get_mut(source_id)
            .and_then(|source| source.track_mut(layer))
        else {
            return;
        };
        set_track_duration(track, duration, now);
    }
}

fn set_track_duration(track: &mut PlaybackTrack, duration: f64, now: Instant) {
    let Some(duration) = normalize_duration(Some(duration)) else {
        return;
    };
    if track.duration == Some(duration) {
        return;
    }
    if track.video {
        track.advance_to(now);
    }
    let previous = (track.position, track.status, track.out_seconds);
    track.duration = Some(duration);
    if let Err(error) = track.validate_and_clamp_trim(duration) {
        track.error = Some(error);
        track.status = PlaybackStatus::Ended;
        track.clock_revision = track.clock_revision.saturating_add(1);
        return;
    }
    track.position = clamp_position(track.position, Some(duration));
    if track.position >= duration && !track.looping {
        track.status = PlaybackStatus::Ended;
    }
    track.anchor = now;
    if !track.video || previous != (track.position, track.status, track.out_seconds) {
        track.restart_decoder(track.position == 0.0);
    }
}

fn sync_decoded_video_duration(track: Option<&mut PlaybackTrack>, scene: &Value, now: Instant) {
    let Some(track) = track.filter(|track| {
        track.duration.is_none() && (!track.looping || track.loop_options.is_some())
    }) else {
        return;
    };
    let Some(path) = scene
        .get("backgroundMediaPath")
        .or_else(|| scene.get("backgroundMediaUrl"))
        .and_then(crate::native_media::resolve_media_path)
    else {
        return;
    };
    if let Some(duration) = track
        .selection_id
        .as_ref()
        .and_then(|id| crate::native_render::measured_video_duration(&path, id))
    {
        set_track_duration(track, duration, now);
    }
}

const SCROLL_CONTENT_EPHEMERAL_FIELDS: &[&str] = &[
    "outputFrozen",
    "freezeReset",
    "scrollContentKey",
    "backgroundPlaybackState",
    "musicPlaybackState",
    "transportPlaybackPaused",
    "audioSettings",
    "nativeAudioLayers",
    "nativeAudioActive",
    "nativeAudioTapDroppedBlocks",
    "audioPath",
    "audioUrl",
    "label",
    "currentTime",
    "capturedAt",
    "clockRevision",
    "playbackTime",
];

/// Produce a deterministic visual identity for a native output payload.
///
/// Output playback snapshots and audio routing are deliberately excluded:
/// they can change every frame without changing the cue that is on screen.
/// Object keys are sorted recursively so display and NDI get the same identity
/// even when their input maps were assembled in a different order.
pub(crate) fn scroll_content_key_for_value(value: &Value) -> String {
    let canonical = canonical_scroll_value(value, true);
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn canonical_scroll_value(value: &Value, top_level: bool) -> Value {
    match value {
        Value::Object(object) => {
            let mut entries = object
                .iter()
                .filter(|(key, _)| {
                    !top_level || !SCROLL_CONTENT_EPHEMERAL_FIELDS.contains(&key.as_str())
                })
                .map(|(key, value)| {
                    (
                        key.clone(),
                        canonical_scroll_value(value, top_level && key == "announcementOverlay"),
                    )
                })
                .collect::<Vec<_>>();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            let mut canonical = Map::new();
            for (key, value) in entries {
                canonical.insert(key, value);
            }
            Value::Object(canonical)
        }
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| canonical_scroll_value(value, false))
                .collect(),
        ),
        _ => value.clone(),
    }
}

/// Normalize the audio intent consumed by native output and NDI.
///
/// Rust owns this boundary so every native output consumer receives the same
/// safe device, gain, delay, and routing shape.
pub(crate) fn normalize_audio_settings_value(value: &Value) -> Value {
    let source = value.as_object();
    let mut normalized = Map::new();
    normalized.insert(
        "main".to_string(),
        normalize_audio_section(source.and_then(|value| value.get("main")), false),
    );
    normalized.insert(
        "sdiNdi".to_string(),
        normalize_audio_section(source.and_then(|value| value.get("sdiNdi")), true),
    );
    normalized.insert(
        "inspector".to_string(),
        normalize_inspector_audio(source.and_then(|value| value.get("inspector"))),
    );
    Value::Object(normalized)
}

/// Operator monitor audio for the renderer's inspector preview; native outputs ignore it.
fn normalize_inspector_audio(value: Option<&Value>) -> Value {
    let source = value.and_then(Value::as_object);
    json!({
        "device": source.and_then(|value| value.get("device")).and_then(Value::as_str).unwrap_or("system"),
        "deviceLabel": source.and_then(|value| value.get("deviceLabel")).and_then(Value::as_str).unwrap_or(""),
        "level": clamp_audio_level(source.and_then(|value| value.get("level"))),
        "routing": normalize_audio_routing(source.and_then(|value| value.get("routing"))),
    })
}

fn normalize_audio_section(value: Option<&Value>, default_enabled: bool) -> Value {
    let source = value.and_then(Value::as_object);
    let mut normalized = Map::new();
    if let Some(device) = source
        .and_then(|value| value.get("device"))
        .and_then(Value::as_str)
    {
        normalized.insert("device".to_string(), json!(device));
    } else if !default_enabled {
        normalized.insert("device".to_string(), json!("system"));
    }
    if let Some(device_label) = source
        .and_then(|value| value.get("deviceLabel"))
        .and_then(Value::as_str)
    {
        normalized.insert("deviceLabel".to_string(), json!(device_label));
    } else if !default_enabled {
        normalized.insert("deviceLabel".to_string(), json!(""));
    }
    if let Some(enabled) = source
        .and_then(|value| value.get("enabled"))
        .and_then(Value::as_bool)
    {
        normalized.insert("enabled".to_string(), json!(enabled));
    } else if default_enabled {
        normalized.insert("enabled".to_string(), json!(true));
    }
    normalized.insert(
        "level".to_string(),
        json!(clamp_audio_level(
            source.and_then(|value| value.get("level"))
        )),
    );
    normalized.insert(
        "delay".to_string(),
        json!(normalize_audio_delay(
            source.and_then(|value| value.get("delay"))
        )),
    );
    normalized.insert(
        "routing".to_string(),
        normalize_audio_routing(source.and_then(|value| value.get("routing"))),
    );
    Value::Object(normalized)
}

fn normalize_audio_routing(value: Option<&Value>) -> Value {
    let source = value.and_then(Value::as_object);
    let device_channels = source
        .and_then(|value| value.get("deviceChannels"))
        .and_then(json_number)
        .filter(|value| *value != 0.0)
        .map(|value| value.round() as i64)
        .unwrap_or(DEFAULT_AUDIO_DEVICE_CHANNELS)
        .clamp(1, MAX_AUDIO_DEVICE_CHANNELS);
    let incoming_channels = source
        .and_then(|value| value.get("proChannels"))
        .and_then(Value::as_array);
    let highest_authored_channel = incoming_channels
        .into_iter()
        .flatten()
        .filter_map(|channel| channel.get("id").and_then(Value::as_str))
        .filter_map(|id| {
            id.strip_prefix("pro-")
                .and_then(|number| number.parse::<usize>().ok())
        })
        .filter(|number| (1..=LOGICAL_AUDIO_CHANNELS).contains(number))
        .max()
        .unwrap_or(0);
    let channel_count = incoming_channels
        .map(|channels| channels.len())
        .unwrap_or(0)
        .max(highest_authored_channel)
        .clamp(2, LOGICAL_AUDIO_CHANNELS);
    let channels = (0..channel_count)
        .map(|index| {
            let id = format!("pro-{}", index + 1);
            let default_label = format!("Pro Channel {}", index + 1);
            let incoming = incoming_channels
                .and_then(|values| {
                    values.iter().find(|value| {
                        value
                            .get("id")
                            .and_then(Value::as_str)
                            .is_some_and(|incoming_id| incoming_id == id.as_str())
                    })
                })
                .and_then(Value::as_object);
            let incoming_channel_map = incoming.and_then(|value| value.get("channels"));
            let incoming_modes = incoming.and_then(|value| value.get("modes"));
            let mut channel = Map::new();
            channel.insert("id".to_string(), json!(id));
            channel.insert(
                "label".to_string(),
                json!(incoming
                    .and_then(|value| value.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or(default_label.as_str())),
            );
            let mut channel_map = Map::new();
            for device_channel in 1..=device_channels {
                let key = device_channel.to_string();
                let default_enabled = match index {
                    0 => device_channel == 1,
                    1 => device_channel == 2,
                    _ => false,
                };
                let enabled = incoming_channel_map
                    .and_then(|value| value.get(&key))
                    .and_then(Value::as_bool)
                    .unwrap_or(default_enabled);
                channel_map.insert(key, json!(enabled));
            }
            channel.insert("channels".to_string(), Value::Object(channel_map));
            channel.insert(
                "modes".to_string(),
                json!({
                    "mute": incoming_modes
                        .and_then(|value| value.get("mute"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    "solo": incoming_modes
                        .and_then(|value| value.get("solo"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    "tone": incoming_modes
                        .and_then(|value| value.get("tone"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                }),
            );
            Value::Object(channel)
        })
        .collect::<Vec<_>>();
    let device_modes: Map<String, Value> = (1..=device_channels)
        .map(|channel| {
            let key = channel.to_string();
            let modes = source
                .and_then(|value| value.get("deviceModes"))
                .and_then(|value| value.get(&key));
            let on = |mode: &str| {
                modes
                    .and_then(|value| value.get(mode))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            };
            let modes = json!({"mute": on("mute"), "tone": on("tone")});
            (key, modes)
        })
        .collect();
    json!({
        "deviceChannels": device_channels,
        "deviceModes": device_modes,
        "proChannels": channels,
    })
}

fn clamp_audio_level(value: Option<&Value>) -> f64 {
    value
        .and_then(json_number)
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
        .clamp(-60.0, 6.0)
}

fn normalize_audio_delay(value: Option<&Value>) -> i64 {
    value
        .and_then(json_number)
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
        .max(0.0)
        .round() as i64
}

/// A taken picture, and when it goes on air if it has a delay.
type DelayedPicture = (String, Option<u64>);

fn picture_identity(content: &Value) -> Option<String> {
    let url = content
        .get("backgroundMediaPath")
        .or_else(|| content.get("backgroundMediaUrl"))
        .and_then(Value::as_str)
        .filter(|_| content["backgroundMediaType"] == "image")?;
    Some(track_identity(url, content.get("backgroundSelectionId")))
}

fn sync_media_track(media: &mut Option<PlaybackTrack>, content: &Value, now: Instant) {
    let media_type = content
        .get("backgroundMediaType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let url = content
        .get("backgroundMediaPath")
        .or_else(|| content.get("backgroundMediaUrl"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !media_type.eq_ignore_ascii_case("video") || url.trim().is_empty() {
        *media = None;
        return;
    }
    let selection_id = content.get("backgroundSelectionId").cloned();
    let identity = track_identity(url, selection_id.as_ref());
    let looping = content
        .get("backgroundPlayback")
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case("loop"));
    if let Some(track) = media.as_mut().filter(|track| track.identity == identity) {
        let paused = transport_paused(content, PlaybackLayer::Media);
        if let Some(duration) = duration_from_content(content) {
            track.duration = Some(duration);
            if let Err(error) = track.validate_and_clamp_trim(duration) {
                track.error = Some(error);
                track.status = PlaybackStatus::Ended;
            }
        }
        track.advance_to(now);
        if looping != track.looping {
            track.looping = looping;
            track.restart_decoder(track.position == 0.0);
        }
        // Canonical content reports an ended video as paused.
        let next_status = if track.status == PlaybackStatus::Ended {
            PlaybackStatus::Ended
        } else if paused {
            PlaybackStatus::Paused
        } else {
            PlaybackStatus::Playing
        };
        if next_status != track.status {
            track.status = next_status;
            track.anchor = now;
        }
        return;
    }
    let state = content
        .get("backgroundPlaybackState")
        .and_then(Value::as_object);
    let state_status = PlaybackStatus::from_value(
        state.and_then(|value| value.get("status")),
        PlaybackStatus::Playing,
    );
    let status = if state_status == PlaybackStatus::Ended {
        PlaybackStatus::Ended
    } else if let Some(paused) = transport_pause_state(content, PlaybackLayer::Media) {
        if paused {
            PlaybackStatus::Paused
        } else {
            PlaybackStatus::Playing
        }
    } else {
        state_status
    };
    let duration = duration_from_state_or_content(state, content);
    let position = state
        .and_then(|value| value.get("currentTime"))
        .and_then(json_number)
        .unwrap_or(0.0);
    let previous_position = media
        .as_mut()
        .filter(|track| track.identity == track_identity(url, track.selection_id.as_ref()))
        .map(|track| {
            track.advance_to(now);
            (
                track.position,
                track.status,
                track.delay_remaining,
                track.loop_iteration,
            )
        });
    let mut track = PlaybackTrack::new(
        identity,
        selection_id,
        duration,
        position,
        status,
        looping,
        now,
    );
    track.video = true;
    if let Some(transport) = content
        .get("backgroundTransport")
        .and_then(Value::as_object)
    {
        track.loop_options = transport
            .get("loopOptions")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        track.reset_repeats();
        track.in_seconds = transport
            .get("inSeconds")
            .and_then(json_number)
            .expect("validated media transport in point");
        track.out_seconds = transport.get("outSeconds").and_then(json_number);
        track.rate = transport
            .get("rate")
            .and_then(json_number)
            .expect("validated media transport rate");
        track.delay_remaining = transport
            .get("delaySeconds")
            .and_then(json_number)
            .expect("validated media transport delay");
        let continue_playback = match transport.get("retrigger").and_then(Value::as_str) {
            Some("continue") => true,
            Some("automatic") => {
                content.get("backgroundBehavior").and_then(Value::as_str) == Some("background")
                    && content.get("backgroundPlayback").and_then(Value::as_str) == Some("loop")
            }
            _ => false,
        };
        track.position = track.in_seconds;
        track.prepared_start = position <= track.in_seconds;
        if let Some((position, status, delay, iteration)) =
            previous_position.filter(|_| continue_playback)
        {
            track.prepared_start = false;
            track.position = position;
            track.status = status;
            track.delay_remaining = delay;
            if track
                .loop_options
                .as_ref()
                .is_none_or(|options| options.count.is_none())
            {
                track.loop_iteration = iteration;
            }
        }
        track.position = track.position.max(track.in_seconds);
        if let Some(end) = track.out_seconds.or(track.duration) {
            track.position = track.position.min(end);
        }
        if let Some(duration) = track.duration {
            if let Err(error) = track.validate_and_clamp_trim(duration) {
                track.error = Some(error);
                track.status = PlaybackStatus::Ended;
            }
        }
    }
    track.loop_from_start = track.position == 0.0;
    *media = Some(track);
}

fn sync_music_track(source: &mut SourcePlayback, content: &Value, now: Instant) {
    let url = content
        .get("audioPath")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .or_else(|| content.get("audioUrl").and_then(Value::as_str))
        .unwrap_or_default();
    if url.trim().is_empty() {
        source.music = None;
        return;
    }
    let selection = content.get("audioSelectionId").cloned();
    let identity = track_identity(url, selection.as_ref());
    if source
        .music
        .as_ref()
        .is_some_and(|track| track.identity == identity)
    {
        let paused = transport_paused(content, PlaybackLayer::Music);
        let track = source.music.as_mut().expect("track identity was checked");
        track.advance_to(now);
        let next_status = if paused {
            PlaybackStatus::Paused
        } else if track.status == PlaybackStatus::Paused {
            PlaybackStatus::Playing
        } else {
            track.status
        };
        if next_status != track.status {
            track.status = next_status;
            track.anchor = now;
            track.clock_revision = track.clock_revision.saturating_add(1);
        }
        return;
    }
    let status = if transport_paused(content, PlaybackLayer::Music) {
        PlaybackStatus::Paused
    } else {
        PlaybackStatus::Playing
    };
    source.music = Some(PlaybackTrack::new(
        identity, selection, None, 0.0, status, false, now,
    ));
}

fn duration_from_state_or_content(
    state: Option<&Map<String, Value>>,
    content: &Value,
) -> Option<f64> {
    state
        .and_then(|value| value.get("duration"))
        .and_then(json_number)
        .or_else(|| content.get("duration").and_then(json_number))
        .and_then(|value| normalize_duration(Some(value)))
}

fn duration_from_content(content: &Value) -> Option<f64> {
    content
        .get("duration")
        .and_then(json_number)
        .and_then(|value| normalize_duration(Some(value)))
}

fn transport_paused(content: &Value, layer: PlaybackLayer) -> bool {
    transport_pause_state(content, layer).unwrap_or(false)
}

fn transport_pause_state(content: &Value, layer: PlaybackLayer) -> Option<bool> {
    content
        .get("transportPlaybackPaused")
        .and_then(Value::as_object)
        .and_then(|value| value.get(layer.as_str()))
        .and_then(Value::as_bool)
}

fn track_identity(url: &str, selection_id: Option<&Value>) -> String {
    format!(
        "{}|{}",
        url.trim(),
        selection_id.map(value_key).unwrap_or_default()
    )
}

fn value_key(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn json_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(value) => value.as_f64(),
        Value::String(value) => value.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn normalize_duration(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value > 0.0)
}

fn clamp_position(value: f64, duration: Option<f64>) -> f64 {
    let value = value.max(0.0);
    duration.map_or(value, |duration| value.min(duration))
}

pub(crate) fn unix_time_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

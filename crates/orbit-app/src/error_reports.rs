//! Error reports to Sentry (`docs/error-reports.md`), for builds made with `PRESENTER_ORBIT_SENTRY_DSN`.
//!
//! A report holds only text that stands in the source code: `known_text` replaces an error message with the source
//! literals it was made from, and drops the rest. Titles, file names and slide text therefore cannot leave the
//! computer. Nothing is sent until the operator has answered the notice (`generalSettings.errorReports`).

pub mod crashes;
mod notice;
mod outbox;

pub use notice::{crash_texts, ErrorReportsNotice};

use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gpui::App;
use orbit_host::diagnostics::LogLevel;
use sentry::protocol::{
    Breadcrumb, DebugImage, Event, Exception, Frame, Level, Mechanism, Stacktrace,
};
use sentry::{Client, ClientOptions};
use serde_json::Value;

use crate::locked::Locked;
use crate::state::runtime::Runtime;

/// `TEMPLATES`: the string literals of the source, cut at their placeholders. Empty without a DSN.
mod templates {
    include!(concat!(env!("OUT_DIR"), "/error-templates.rs"));
}

const ENVIRONMENT: &str = "production";
const MAX_REPORTS: usize = 50;
const MAX_BREADCRUMBS: usize = 30;
const FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

static REPORTER: OnceLock<Reporter> = OnceLock::new();

struct Reporter {
    client: Client,
    outbox: Arc<outbox::Outbox>,
    settings: PathBuf,
    crashes: PathBuf,
    process: &'static str,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Each different error is sent once per run, so a failing frame loop cannot flood the network.
    sent: HashSet<String>,
    breadcrumbs: VecDeque<Breadcrumb>,
}

fn dsn() -> Option<&'static str> {
    option_env!("PRESENTER_ORBIT_SENTRY_DSN")
        .map(str::trim)
        .filter(|dsn| !dsn.is_empty())
}

fn release(version: &str) -> String {
    format!("presenter-orbit@{version}")
}

pub fn configured() -> bool {
    dsn().is_some()
}

/// `data_directory` is the folder with the `settings.json` of the user interface, also in the output process.
pub fn install(data_directory: PathBuf, process: &'static str) {
    let Some(dsn) = dsn() else { return };
    let settings = data_directory.join("settings.json");
    // A folder per process, so that the two never send the same file.
    let folder = data_directory.join("error-reports").join(process);
    let outbox = dsn
        .parse::<sentry::types::Dsn>()
        .map_err(|error| error.to_string())
        .and_then(|dsn| {
            outbox::Outbox::start(&dsn, folder, settings.clone()).map_err(|error| error.to_string())
        });
    let outbox = match outbox {
        Ok(outbox) => Arc::new(outbox),
        Err(error) => {
            eprintln!("[error-reports] {error}");
            return;
        }
    };
    let transport: Arc<dyn sentry::Transport> = outbox.clone();
    // Without the SDK defaults, which read the environment and send the panic text.
    let options = ClientOptions::new()
        .dsn(dsn)
        .release(release(env!("CARGO_PKG_VERSION")))
        .environment(ENVIRONMENT)
        .default_integrations(false)
        .transport(move |_: &ClientOptions| transport.clone())
        .add_integration(sentry::integrations::debug_images::DebugImagesIntegration::new())
        .add_integration(sentry::integrations::contexts::ContextIntegration::new())
        .before_send(|event| Some(without_computer_details(event)));
    let crashes = crashes::folder(&data_directory);
    if answer(&settings) == Some(false) {
        if let Err(error) = crashes::delete_all(&crashes) {
            eprintln!("[error-reports] {error}");
        }
    }
    let installed = REPORTER.set(Reporter {
        client: Client::with_options(options),
        outbox,
        settings,
        crashes: crashes.clone(),
        process,
        state: Mutex::default(),
    });
    if installed.is_ok() {
        orbit_host::diagnostics::observe(|event, level, subsystem, message| {
            // The panic hook reports a panic itself, with its location.
            if event != "panic" {
                if let Some(reporter) = REPORTER.get() {
                    reporter.record(event, level, subsystem, message);
                }
            }
        });
        #[cfg(windows)]
        if let Err(error) = crashes::install(crashes, process) {
            eprintln!("[error-reports] {error}");
        }
    }
}

/// The SDK adds the computer name, and the loaded modules with their full paths.
fn without_computer_details(mut event: Event<'static>) -> Event<'static> {
    event.server_name = None;
    for image in &mut event.debug_meta.to_mut().images {
        if let DebugImage::Symbolic(image) = image {
            image.name = file_name(&image.name);
            image.debug_file = image.debug_file.as_deref().map(file_name);
        }
    }
    event
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

pub fn report_panic(info: &PanicHookInfo<'_>, message: &str) {
    let Some(reporter) = REPORTER.get() else {
        return;
    };
    let location = info
        .location()
        .map_or_else(|| "unknown location".to_string(), ToString::to_string);
    let text = match known_text(message) {
        Some(text) => format!("{location}: {text}"),
        None => location,
    };
    reporter.send("panic", Level::Fatal, "app", text);
    // Such a panic ends the user interface. The output process survives most panics and must not wait.
    if reporter.process == "app" && std::thread::current().name() == Some("main") {
        flush();
    }
}

/// Gives what still waits a moment to leave before the process ends. The rest is sent at the next start.
pub fn flush() {
    if let Some(reporter) = REPORTER.get() {
        reporter.client.flush(Some(FLUSH_TIMEOUT));
    }
}

/// Reports the errors that only the interface shows. Host errors are in the diagnostics log already.
pub fn watch(runtime: &Runtime, cx: &mut App) {
    if REPORTER.get().is_none() {
        return;
    }
    let mut last = String::new();
    cx.observe(&runtime.output, move |output, cx| {
        let error = output.read(cx).error.as_deref().unwrap_or_default();
        if last != error {
            last = error.to_string();
            report_shown(&last);
        }
    })
    .detach();
    let mut last = String::new();
    cx.observe(&runtime.status, move |status, cx| {
        let message = &status.read(cx).message;
        if last != *message {
            last.clone_from(message);
            report_shown(&last);
        }
    })
    .detach();
}

fn report_shown(message: &str) {
    // The status line also shows progress, but that text comes from the translations and not from the source.
    if let (Some(reporter), Some(text)) = (REPORTER.get(), known_text(message)) {
        let logged = reporter
            .state
            .locked()
            .sent
            .iter()
            .any(|sent| sent.ends_with(&text));
        if !logged {
            reporter.send("shown-error", Level::Error, "interface", text);
        }
    }
}

impl Reporter {
    fn record(&self, event: &str, level: LogLevel, subsystem: &str, message: Option<&str>) {
        let text = message.and_then(known_text);
        let level = match level {
            LogLevel::Info => Level::Info,
            LogLevel::Warn => Level::Warning,
            LogLevel::Error => Level::Error,
        };
        if level != Level::Info {
            self.send(event, level, subsystem, text.clone().unwrap_or_default());
        }
        let breadcrumb = Breadcrumb {
            category: Some(subsystem.to_string()),
            level,
            message: Some(match text {
                Some(text) => format!("{event}: {text}"),
                None => event.to_string(),
            }),
            ..Default::default()
        };
        let mut state = self.state.locked();
        let repeated = state
            .breadcrumbs
            .back()
            .is_some_and(|last| last.message == breadcrumb.message);
        if !repeated {
            if state.breadcrumbs.len() == MAX_BREADCRUMBS {
                state.breadcrumbs.pop_front();
            }
            state.breadcrumbs.push_back(breadcrumb);
        }
    }

    fn send(&self, event: &str, level: Level, subsystem: &str, text: String) {
        let key = format!("{event}: {text}");
        let is_new = |state: &State| state.sent.len() < MAX_REPORTS && !state.sent.contains(&key);
        if !is_new(&self.state.locked()) || answer(&self.settings) != Some(true) {
            return;
        }
        let breadcrumbs = {
            let mut state = self.state.locked();
            if !is_new(&state) {
                return;
            }
            state.sent.insert(key);
            state.breadcrumbs.iter().cloned().collect::<Vec<_>>()
        };
        // Only addresses: looking up names takes long, and Sentry has the symbols of the release.
        let frames = backtrace::Backtrace::new_unresolved()
            .frames()
            .iter()
            .map(|frame| Frame {
                instruction_addr: Some(frame.ip().into()),
                ..Default::default()
            })
            .collect();
        let report = Event {
            level,
            logger: Some(subsystem.to_string()),
            fingerprint: Cow::Owned(vec![event.to_string().into(), text.clone().into()]),
            tags: [
                ("process".to_string(), self.process.to_string()),
                ("subsystem".to_string(), subsystem.to_string()),
            ]
            .into(),
            breadcrumbs: breadcrumbs.into(),
            exception: vec![Exception {
                ty: event.to_string(),
                value: (!text.is_empty()).then_some(text),
                stacktrace: Stacktrace::from_frames_reversed(frames),
                mechanism: Some(Mechanism {
                    ty: "orbit".into(),
                    handled: Some(event != "panic"),
                    ..Default::default()
                }),
                ..Default::default()
            }]
            .into(),
            ..Default::default()
        };
        self.client.capture_event(report, None);
    }
}

/// What the operator chose; `None` without an answer or readable settings. Read from the file, so a change in the
/// settings also reaches the output process at once.
fn answer(settings: &Path) -> Option<bool> {
    let settings: Value = serde_json::from_slice(&std::fs::read(settings).ok()?).ok()?;
    settings["generalSettings"]["errorReports"].as_bool()
}

/// The parts of `message` that stand in the source, with `{}` for everything else.
fn known_text(message: &str) -> Option<String> {
    let message = message.trim();
    let best = templates::TEMPLATES
        .iter()
        .filter_map(|template| Some((*template, last_value(template, message)?)))
        .max_by_key(|(template, _)| template.iter().map(|part| part.len()).sum::<usize>());
    if let Some((template, cause)) = best {
        let text = template.join("{}");
        return Some(match cause_text(cause) {
            Some(cause) => format!("{text} <- {cause}"),
            None => text,
        });
    }
    let (context, cause) = message.split_once(": ")?;
    match (known_text(context), cause_text(cause)) {
        (Some(context), Some(cause)) => Some(format!("{context}: {cause}")),
        (context, cause) => context.or(cause),
    }
}

/// The error inside an error: known text, or else the number the operating system gave.
fn cause_text(cause: &str) -> Option<String> {
    known_text(cause).or_else(|| {
        let (_, code) = cause.split_once("(os error ")?;
        let code: i32 = code.split_once(')')?.0.parse().ok()?;
        Some(format!("os error {code}"))
    })
}

/// Whether `message` was made from `template`, and then the text in its last placeholder.
fn last_value<'a>(template: &[&str], message: &'a str) -> Option<&'a str> {
    let (first, others) = template.split_first()?;
    let mut rest = message.strip_prefix(first)?;
    let Some((last, middle)) = others.split_last() else {
        return rest.is_empty().then_some("");
    };
    for part in middle {
        rest = &rest[rest.find(part)? + part.len()..];
    }
    rest.strip_suffix(last)
}

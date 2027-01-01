//! Program output in its own process, so a crash of the UI process does not take output off air.
//! `protocol` is the wire format, `server` runs in the output process (`orbit-app --output-process`), and
//! `client` is the UI side link that starts, attaches to, and supervises it.

pub mod client;

pub mod protocol;

/// The link to the output process, kept as host state. Empty until the host has started; a host without this
/// state keeps its output in its own process (the tests).
#[derive(Default)]
pub struct OutputRoute(
    pub std::sync::OnceLock<std::sync::Arc<client::OutputLink>>,
    std::sync::Mutex<bool>,
    pub(crate) std::sync::Mutex<()>,
    pub(crate) std::sync::atomic::AtomicU64,
);

/// The pictures the program shows, as the preview in the app gets them.
pub fn program_pictures(host: &orbit_host::Host) -> orbit_host::ProgramPicture {
    let host = host.clone();
    let mut stream = client::MonitorStream::default();
    Box::new(move |screen, width, height| {
        let link = host
            .try_state::<OutputRoute>()
            .and_then(|route| route.0.get());
        match link {
            Some(link) => link.monitor_frame(&mut stream, screen, 0, width, height),
            None => Ok(None),
        }
    })
}

impl OutputRoute {
    pub fn start(
        &self,
        config: impl FnOnce() -> Result<client::Config, String>,
    ) -> Result<bool, String> {
        use crate::locked::Locked;

        let closing = self.1.locked();
        if *closing {
            return Ok(false);
        }
        if self.0.get().is_some() {
            return Err("The output link is already started.".into());
        }
        self.0
            .set(client::OutputLink::start(config()?))
            .map_err(|_| "The output link is already started.".to_string())?;
        Ok(true)
    }

    pub fn shutdown(&self) {
        use crate::locked::Locked;

        *self.1.locked() = true;
        if let Some(link) = self.0.get() {
            link.shutdown();
        }
    }
}
pub mod server;

/// Entry of `orbit-app --output-process <arguments>`. The returned code is the process exit code.
pub fn run_process(arguments: impl Iterator<Item = String>) -> i32 {
    let options = match server::parse_options(arguments) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("[output-process] {error}");
            return 2;
        }
    };
    orbit_host::allow_hardware_decoding();
    #[cfg(windows)]
    // The output windows are created on a thread of this process, and nothing else sets its awareness.
    unsafe {
        use windows::Win32::UI::HiDpi::{
            AreDpiAwarenessContextsEqual, GetThreadDpiAwarenessContext,
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        let wanted = DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
        // Setting fails with access denied once awareness is fixed, for example by the executable manifest.
        if SetProcessDpiAwarenessContext(wanted).is_err()
            && !AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), wanted).as_bool()
        {
            eprintln!("[output-process] The process is not per-monitor DPI aware (v2).");
            return 1;
        }
    }
    #[cfg(all(not(test), target_os = "macos"))]
    if let Err(error) = crate::native_outputs::initialize_app() {
        eprintln!("[output-process] {error}");
        return 1;
    }
    server::run(options)
}

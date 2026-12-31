//! The output process: a second `Host` that owns the windows, NDI senders, audio sinks, and program compositor,
//! and takes its scene from one controller over loopback TCP. It outlives the controller for a grace period, so
//! a UI crash leaves the last accepted picture on air.

use std::io::{self, Read};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orbit_host::{
    DesktopIntegration, DisplayBounds, Host, HostEvents, HostParts, Monitor, PhysicalPosition,
    Updater, Window, WindowSystem,
};
use serde_json::{json, Value};

use super::protocol::{
    read_message, remove_endpoint, write_endpoint, write_message, Endpoint, FromOutput, ToOutput,
    EVENTS_FORWARDED, EXIT_LOCKED, INVOKE_ALLOWED, LOCK_FILE, VERSION,
};
use crate::locked::Locked;
use crate::native_outputs::NativeOutputs;

pub const DEFAULT_GRACE: Duration = Duration::from_secs(30 * 60);
/// A freshly started output process that is never attached exits after this long.
const INITIAL_WAIT: Duration = Duration::from_secs(30);
/// A connection that does not say hello in this time is dropped.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PENDING_EVENTS: usize = 64;

type Task = Box<dyn FnOnce() + Send + 'static>;

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub data_dir: PathBuf,
    /// A test seam: no monitors and no windows, so no test opens a window on a display.
    pub inert: bool,
    pub grace: Duration,
}

/// `--data-dir <path>` is required. `--inert` and `--grace-seconds <n>` are hidden test seams.
pub fn parse_options(mut arguments: impl Iterator<Item = String>) -> Result<Options, String> {
    let (mut data_dir, mut inert, mut grace) = (None, false, DEFAULT_GRACE);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--data-dir" => {
                data_dir = Some(PathBuf::from(
                    arguments.next().ok_or("--data-dir requires a path.")?,
                ))
            }
            "--inert" => inert = true,
            "--grace-seconds" => {
                grace = Duration::from_secs(
                    arguments
                        .next()
                        .and_then(|seconds| seconds.parse().ok())
                        .ok_or("--grace-seconds requires a whole number.")?,
                )
            }
            other => return Err(format!("Unknown output process argument '{other}'.")),
        }
    }
    Ok(Options {
        data_dir: data_dir.ok_or("--data-dir is required.")?,
        inert,
        grace,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Waiting(Instant),
    Controlled,
    Orphaned(Instant),
    Exiting,
}

/// Who controls the output process, and when it should end. Time comes in as an argument.
pub struct Lifecycle {
    phase: Phase,
    initial_wait: Duration,
    grace: Duration,
}

impl Lifecycle {
    pub fn new(now: Instant, initial_wait: Duration, grace: Duration) -> Self {
        Self {
            phase: Phase::Waiting(now),
            initial_wait,
            grace,
        }
    }

    /// False when another controller holds the output, or the process is ending.
    pub fn attach(&mut self) -> bool {
        let free = matches!(self.phase, Phase::Waiting(_) | Phase::Orphaned(_));
        if free {
            self.phase = Phase::Controlled;
        }
        free
    }

    pub fn detach(&mut self, now: Instant) {
        if self.phase == Phase::Controlled {
            self.phase = Phase::Orphaned(now);
        }
    }

    pub fn shutdown(&mut self) {
        self.phase = Phase::Exiting;
    }

    pub fn poll(&mut self, now: Instant, has_outputs: bool) -> Phase {
        match self.phase {
            Phase::Waiting(since) if now.duration_since(since) >= self.initial_wait => {
                self.phase = Phase::Exiting
            }
            Phase::Orphaned(since) if now.duration_since(since) >= self.grace || !has_outputs => {
                self.phase = Phase::Exiting
            }
            _ => {}
        }
        self.phase
    }
}

struct Sink {
    stream: TcpStream,
    writing: Mutex<()>,
    retired: AtomicBool,
}

impl Sink {
    fn send(&self, message: &FromOutput) -> Result<(), String> {
        let _writing = self.writing.locked();
        write_message(&mut &self.stream, message)
    }

    fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Read for &Sink {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        while !self.retired.load(Ordering::Acquire) {
            match (&self.stream).read(bytes) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                result => return result,
            }
        }
        Ok(0)
    }
}

pub(super) struct Control {
    lifecycle: Lifecycle,
    controller: Option<u32>,
    sink: Option<Arc<Sink>>,
    /// Events raised while nobody is attached, delivered at the next attach.
    pending: Vec<(String, Value)>,
}

struct ControllerLease<'a> {
    control: &'a Mutex<Control>,
    sink: &'a Arc<Sink>,
    shutdown: bool,
}

impl Drop for ControllerLease<'_> {
    fn drop(&mut self) {
        let _ = self.sink.stream.shutdown(Shutdown::Both);
        let mut control = self.control.locked();
        if !control
            .sink
            .as_ref()
            .is_some_and(|sink| Arc::ptr_eq(sink, self.sink))
        {
            return;
        }
        control.controller = None;
        control.sink = None;
        if self.shutdown {
            control.lifecycle.shutdown();
        } else {
            control.lifecycle.detach(Instant::now());
        }
    }
}

/// Forwards the allowed host events to the controller and drops the rest.
pub(super) struct OutputEvents(pub Arc<Mutex<Control>>);

impl HostEvents for OutputEvents {
    fn emit(&self, event: &str, payload: Value) -> Result<(), String> {
        if !EVENTS_FORWARDED.contains(&event) {
            return Ok(());
        }
        let mut control = self.0.locked();
        match control.sink.clone() {
            Some(sink) => {
                drop(control);
                let message = FromOutput::Event {
                    event: event.to_string(),
                    payload,
                };
                sink.send(&message)
            }
            None => {
                if control.pending.len() < MAX_PENDING_EVENTS {
                    control.pending.push((event.to_string(), payload));
                }
                Ok(())
            }
        }
    }

    fn emit_to(&self, _label: &str, event: &str, payload: Value) -> Result<(), String> {
        self.emit(event, payload)
    }
}

struct OutputWindows {
    outputs: Arc<NativeOutputs>,
    inert: bool,
    tasks: Sender<Task>,
}

impl OutputWindows {
    fn live<T>(&self, call: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        if self.inert {
            return Err("The output process runs without displays.".into());
        }
        call()
    }
}

impl WindowSystem for OutputWindows {
    fn get_window(&self, label: &str) -> Option<Window> {
        self.outputs.get(label)
    }
    fn available_monitors(&self) -> Result<Vec<Monitor>, String> {
        if self.inert {
            return Ok(Vec::new());
        }
        self.outputs.monitors(false)
    }
    fn primary_monitor(&self) -> Result<Option<Monitor>, String> {
        if self.inert {
            return Ok(None);
        }
        Ok(self.outputs.monitors(true)?.into_iter().next())
    }
    fn cursor_position(&self) -> Result<PhysicalPosition<f64>, String> {
        self.live(|| self.outputs.cursor())
    }
    fn run_on_main_thread(&self, task: Task) -> Result<(), String> {
        self.tasks
            .send(task)
            .map_err(|_| "The output process main thread has stopped.".to_string())
    }
    fn output_windows_use_main_thread(&self) -> bool {
        cfg!(target_os = "macos")
    }
    fn create_windowed_output_window(&self, label: &str, title: &str) -> Result<Window, String> {
        self.live(|| self.outputs.create(label, title, None, None))
    }
    fn create_display_output_window(
        &self,
        label: &str,
        title: &str,
        bounds: DisplayBounds,
    ) -> Result<Window, String> {
        self.live(|| self.outputs.create(label, title, Some(bounds), None))
    }
    fn create_output_control_window(
        &self,
        screen_id: &str,
        label: &str,
        owner_label: &str,
        bounds: DisplayBounds,
    ) -> Result<Window, String> {
        self.live(|| {
            self.outputs.create(
                label,
                "Close output",
                Some(bounds),
                Some((screen_id, owner_label)),
            )
        })
    }
    fn prepare_auxiliary_windows(&self) -> Result<Value, String> {
        Err("The output process has no auxiliary windows.".into())
    }
    fn open_auxiliary_window(&self, _: Value) -> Result<Value, String> {
        Err("The output process has no auxiliary windows.".into())
    }
    fn close_auxiliary_window(&self, _: &Value) -> Result<Value, String> {
        Err("The output process has no auxiliary windows.".into())
    }
    fn minimize_main_window(&self) -> Result<(), String> {
        Err("The output process has no main window.".into())
    }
}

struct NoDesktop;

impl DesktopIntegration for NoDesktop {
    fn apply_preferences(&self, _: &Value, _: &Value) -> Result<(), String> {
        Ok(())
    }
}

struct NoUpdater;

impl Updater for NoUpdater {
    fn status(&self) -> Value {
        json!({ "status": "unavailable" })
    }
    fn check(&self, _: &Host, _: bool) -> Result<Value, String> {
        Err("The output process does not update the application.".into())
    }
    fn install(&self, _: &Host) -> Result<Value, String> {
        Err("The output process does not update the application.".into())
    }
}

pub struct Shared {
    pub host: Host,
    /// An inert process holds no outputs, so only the grace ends an orphan; a test cannot hold a window.
    inert: bool,
    token: String,
    control: Arc<Mutex<Control>>,
    /// True once a scene was accepted, so an attaching controller knows there is something on air.
    scene_accepted: AtomicBool,
    /// The last routing applied to the windows, so an unchanged one never recreates them.
    applied_routing: Mutex<Option<Value>>,
}

/// The `screenConfig` an `updateOutputScene` request carries, in a full snapshot or in a patch.
fn requested_routing(request: &Value) -> Option<Value> {
    let carrier = if request["kind"] == "patch" {
        &request["patch"]
    } else {
        &request["snapshot"]
    };
    carrier
        .get("screenConfig")
        .filter(|value| value.is_object())
        .cloned()
}

fn scene_accepted(result: &Value) -> bool {
    result["ok"] == true && result["stale"] != true && result["cacheMiss"] != true
}

impl Shared {
    /// An accepted scene's routing is left in `routing` for the caller to apply once the reply is sent.
    fn invoke(
        &self,
        method: &str,
        args: Vec<Value>,
        routing: &mut Option<Value>,
    ) -> Result<Value, String> {
        if !INVOKE_ALLOWED.contains(&method) {
            return Err(format!("The output process does not accept '{method}'."));
        }
        if method == "controlPlayback"
            && !args
                .first()
                .is_some_and(super::protocol::transport_command_allowed)
        {
            return Err("The output process runs only clock commands for playback.".into());
        }
        let requested = if method == "updateOutputScene" {
            args.first().and_then(requested_routing)
        } else {
            None
        };
        let mut result = catch_unwind(AssertUnwindSafe(|| self.host.invoke(method, args)))
            .map_err(|_| format!("The output process failed while running '{method}'."))??;
        if method == "updateOutputScene" && scene_accepted(&result) {
            self.scene_accepted.store(true, Ordering::Release);
            *routing = requested;
        }
        if matches!(method, "updateOutputScene" | "controlPlayback")
            && scene_accepted(&result)
            && result["revision"].is_u64()
        {
            result["programVideoClocks"] = self.host.program_video_clocks()?;
        }
        Ok(result)
    }

    /// Routing follows the scene: a changed `screenConfig` opens, moves, or closes the windows.
    fn apply_routing(&self, routing: Value) {
        let mut applied = self.applied_routing.locked();
        if applied.as_ref() == Some(&routing) {
            return;
        }
        match self.host.invoke(
            "setDisplayOutputVisibility",
            vec![json!([]), json!(true), routing.clone()],
        ) {
            Ok(_) => *applied = Some(routing),
            Err(error) => {
                let _ = self.host.emit("output:display-error", error);
            }
        }
    }

    fn hello(&self, version: u32, token: &str, bit_depth: &str) -> Result<(), String> {
        if version != VERSION {
            return Err(format!(
                "The output process speaks protocol {VERSION}, not {version}."
            ));
        }
        if token != self.token {
            return Err("The output process token does not match.".into());
        }
        orbit_host::start_output_host(&self.host, bit_depth)
    }

    fn monitor(&self, stream: &mut TcpStream, controller_pid: u32) -> Result<(), String> {
        use super::protocol::MonitorRequest;
        use crate::native_outputs::framing::write_packet;
        let mut last = None;
        let mut feed = std::sync::Weak::<orbit_host::ProgramMonitor>::new();
        let mut serial = 0;
        let mut next_standby = Instant::now();
        stream
            .set_write_timeout(Some(HELLO_TIMEOUT))
            .map_err(|error| error.to_string())?;
        loop {
            let request: MonitorRequest = read_message(stream)?;
            if self.control.locked().controller != Some(controller_pid)
                || request.screen.trim().is_empty()
                || request.screen.len() > 4096
            {
                return Err("Invalid program monitor request.".into());
            }
            if last.as_ref() != Some(&request) {
                feed = std::sync::Weak::new();
            }
            let source = if let Some(active) = feed.upgrade() {
                active
            } else {
                // A surface that has not presented yet (window creation, display mode
                // switch) would freeze the preview. Keep the standby picture moving.
                let Some(active) = self
                    .host
                    .program_monitor(&request.screen)?
                    .filter(|monitor| monitor.presented())
                else {
                    if let Some(wait) = next_standby.checked_duration_since(Instant::now()) {
                        std::thread::sleep(wait);
                    }
                    let started = Instant::now();
                    if let Some(pixels) = self.host.standby_video_frame(
                        &request.screen,
                        request.width,
                        request.height,
                    )? {
                        next_standby = started + Duration::from_nanos(1_000_000_000 / 60);
                        write_packet(stream, &pixels)?;
                    } else {
                        write_packet(stream, &[])?;
                    }
                    continue;
                };
                serial = 0;
                feed = Arc::downgrade(&active);
                active
            };
            match source.next(serial, request.width, request.height)? {
                Some((number, pixels)) => {
                    serial = number;
                    write_packet(stream, &pixels)?;
                }
                None => {
                    // Recheck routing when a surface stops presenting, including hidden windows.
                    if !self
                        .host
                        .program_monitor(&request.screen)?
                        .is_some_and(|active| Arc::ptr_eq(&active, &source))
                    {
                        feed = std::sync::Weak::new();
                    }
                    // Keep the last picture until the next request resolves the new route.
                    write_packet(stream, &[0])?;
                }
            }
            last = Some(request);
        }
    }

    fn serve(&self, mut stream: TcpStream) {
        // An accepted socket inherits the listener's non-blocking mode on Windows.
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(HELLO_TIMEOUT));
        let controller_pid = match read_message::<ToOutput>(&mut stream) {
            Ok(ToOutput::Monitor {
                version,
                token,
                controller_pid,
            }) if version == VERSION && token == self.token => {
                let _ = self.monitor(&mut stream, controller_pid);
                return;
            }
            Ok(ToOutput::Hello {
                version,
                token,
                controller_pid,
                rendering_bit_depth,
            }) => match self.hello(version, &token, &rendering_bit_depth) {
                Ok(()) => controller_pid,
                Err(reason) => {
                    let _ = write_message(&mut stream, &FromOutput::Reject { reason });
                    return;
                }
            },
            _ => return,
        };
        let sink = Arc::new(Sink {
            stream,
            writing: Mutex::new(()),
            retired: AtomicBool::new(false),
        });
        // A Windows shutdown can leave a blocking read waiting on the old socket.
        // Retry timed reads inside Read so partial messages keep their framing.
        if sink
            .stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .is_err()
            || sink.stream.set_write_timeout(Some(HELLO_TIMEOUT)).is_err()
        {
            return;
        }
        // Publish the sink only while owning its writer, so events cannot overtake Welcome or pending events.
        let hello_writer = sink.writing.locked();
        let pending = {
            let mut control = self.control.locked();
            if !control.lifecycle.attach() {
                let previous = control
                    .sink
                    .clone()
                    .filter(|_| control.controller == Some(controller_pid));
                let busy = FromOutput::Busy {
                    controller_pid: control.controller.unwrap_or_default(),
                };
                drop(control);
                // The controller can lose its half of a socket while ours still blocks on it.
                // Close that socket and let its handler finish before granting a new lease.
                if let Some(previous) = previous {
                    previous.retire();
                }
                let _ = write_message(&mut &sink.stream, &busy);
                return;
            }
            control.controller = Some(controller_pid);
            control.sink = Some(sink.clone());
            std::mem::take(&mut control.pending)
        };
        let mut lease = ControllerLease {
            control: &self.control,
            sink: &sink,
            shutdown: false,
        };
        let welcome = FromOutput::Welcome {
            version: VERSION,
            pid: std::process::id(),
            has_scene: self.scene_accepted.load(Ordering::Acquire),
        };
        let mut live = write_message(&mut &sink.stream, &welcome).is_ok();
        for (event, payload) in pending {
            live = live
                && write_message(&mut &sink.stream, &FromOutput::Event { event, payload }).is_ok();
        }
        drop(hello_writer);
        if live {
            loop {
                let message = match read_message::<ToOutput>(&mut sink.as_ref()) {
                    Ok(message) => message,
                    Err(_) if sink.retired.load(Ordering::Acquire) => break,
                    Err(error) => {
                        orbit_host::record_diagnostic(
                            &self.host,
                            "output-controller-read-failed",
                            orbit_host::diagnostics::LogLevel::Error,
                            "output",
                            Some(&error),
                        );
                        break;
                    }
                };
                let mut routing = None;
                let reply = match message {
                    ToOutput::Invoke { id, method, args } => {
                        let (ok, error) = match self.invoke(&method, args, &mut routing) {
                            Ok(value) => (Some(value), None),
                            Err(error) => (None, Some(error)),
                        };
                        FromOutput::Result { id, ok, error }
                    }
                    ToOutput::Ping => FromOutput::Pong,
                    ToOutput::Shutdown => {
                        lease.shutdown = true;
                        break;
                    }
                    ToOutput::Hello { .. } | ToOutput::Monitor { .. } => FromOutput::Reject {
                        reason: "The controller already said hello.".into(),
                    },
                };
                // Opening or moving windows takes a while; the controller need not wait for it. The next message is
                // read only after the windows follow, so routing still runs in scene order.
                let sent = sink.send(&reply);
                if let Some(routing) = routing {
                    self.apply_routing(routing);
                }
                if sent.is_err() {
                    break;
                }
            }
        }
    }
}

/// Runs the output process until it is told to stop or its grace ends. The returned code is the exit code.
pub fn run(options: Options) -> i32 {
    // The output process keeps its data in a folder inside that of the user interface.
    if let Some(ui_data) = options.data_dir.parent() {
        crate::error_reports::install(ui_data.to_path_buf(), "output");
    }
    match start(options, |host| crate::panic_hook::install(host.clone())) {
        Ok(started) => started.run(),
        Err(code) => code,
    }
}

pub struct Started {
    pub shared: Arc<Shared>,
    listener: TcpListener,
    queue: Receiver<Task>,
    outputs: Arc<NativeOutputs>,
    lock: std::fs::File,
    data_dir: PathBuf,
}

impl Started {
    pub fn run(self) -> i32 {
        main_loop(&self.listener, &self.shared, &self.queue);
        // A real process closes its sockets by exiting; a test stand-in must close the controller's.
        if let Some(sink) = self.shared.control.locked().sink.take() {
            let _ = sink.stream.shutdown(Shutdown::Both);
        }
        orbit_host::stop_output_host(&self.shared.host);
        self.outputs.shutdown();
        remove_endpoint(&self.data_dir);
        drop(self.lock);
        orbit_host::motion_background::finish_warm_up();
        0
    }
}

fn failed(error: impl std::fmt::Display) -> i32 {
    eprintln!("[output-process] {error}");
    1
}

/// Takes the process lock, binds the socket, builds the host, and publishes the endpoint. `Err` is the exit code.
pub(super) fn start(options: Options, on_host: impl FnOnce(&Host)) -> Result<Started, i32> {
    std::fs::create_dir_all(&options.data_dir).map_err(failed)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(options.data_dir.join(LOCK_FILE))
        .map_err(failed)?;
    if lock.try_lock().is_err() {
        return Err(EXIT_LOCKED);
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(failed)?;
    listener.set_nonblocking(true).map_err(failed)?;
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let control = Arc::new(Mutex::new(Control {
        lifecycle: Lifecycle::new(Instant::now(), INITIAL_WAIT, options.grace),
        controller: None,
        sink: None,
        pending: Vec::new(),
    }));
    let (tasks, queue) = channel::<Task>();
    let outputs = Arc::new(NativeOutputs::default());
    let host = Host::new(HostParts {
        events: Arc::new(OutputEvents(control.clone())),
        windows: Arc::new(OutputWindows {
            outputs: outputs.clone(),
            inert: options.inert,
            tasks,
        }),
        desktop: Arc::new(NoDesktop),
        updater: Arc::new(NoUpdater),
        version: env!("CARGO_PKG_VERSION").to_string(),
        runtime: "gpui-output",
        app_data_dir: Ok(options.data_dir.clone()),
        states: orbit_host::host_states(std::thread::current().id()),
    });
    if let Some(ui_data) = options.data_dir.parent() {
        orbit_host::native_fonts::use_directory(ui_data.join("Fonts"));
    }
    outputs.attach(host.clone());
    on_host(&host);
    orbit_host::start_output_tickers(&host).map_err(failed)?;
    write_endpoint(
        &options.data_dir,
        &Endpoint {
            port: listener.local_addr().map_err(failed)?.port(),
            token: token.clone(),
            pid: std::process::id(),
            protocol_version: VERSION,
        },
    )
    .map_err(failed)?;
    Ok(Started {
        shared: Arc::new(Shared {
            host,
            inert: options.inert,
            token,
            control,
            scene_accepted: AtomicBool::new(false),
            applied_routing: Mutex::new(None),
        }),
        listener,
        queue,
        outputs,
        lock,
        data_dir: options.data_dir,
    })
}

/// The main thread serves main-thread tasks and accepts connections; each connection runs on its own thread.
fn main_loop(listener: &TcpListener, shared: &Arc<Shared>, queue: &Receiver<Task>) {
    loop {
        #[cfg(all(not(test), target_os = "macos"))]
        crate::native_outputs::pump_app();
        match queue.recv_timeout(Duration::from_millis(10)) {
            Ok(task) => {
                let _ = catch_unwind(AssertUnwindSafe(task));
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let shared = shared.clone();
                let _ = std::thread::Builder::new()
                    .name("orbit-output-connection".into())
                    .spawn(move || {
                        let _ = catch_unwind(AssertUnwindSafe(|| shared.serve(stream)));
                    });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => eprintln!("[output-process] accept failed: {error}"),
        }
        let has_outputs = shared.inert || orbit_host::has_physical_outputs(&shared.host);
        let phase = shared
            .control
            .locked()
            .lifecycle
            .poll(Instant::now(), has_outputs);
        if phase == Phase::Exiting {
            return;
        }
    }
}

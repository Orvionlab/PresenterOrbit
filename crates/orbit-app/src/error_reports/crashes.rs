//! Crashes outside Rust code and hangs, as a crash file (minidump) that a helper process writes. The file holds
//! parts of the memory, so it stays on the computer until the operator agrees to send that file (`notice.rs`).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sentry::protocol::{Attachment, AttachmentType, Event, Level};
use sentry::{Envelope, Transport};

use super::REPORTER;

#[cfg(windows)]
pub use capture::{install, monitor, watch_for_hangs};

/// `<data folder>/crash-reports/<milliseconds>_<process>_<kind>_<app version>.dmp`
#[derive(Clone)]
pub struct Crash {
    path: PathBuf,
    pub time: SystemTime,
    pub process: String,
    pub kind: String,
    version: String,
    pub bytes: u64,
}

pub(super) fn folder(data_directory: &Path) -> PathBuf {
    data_directory.join("crash-reports")
}

fn read(folder: &Path) -> std::io::Result<Vec<Crash>> {
    let mut crashes = Vec::new();
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(crashes),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().and_then(|name| name.strip_suffix(".dmp")) else {
            continue;
        };
        let mut parts = name.splitn(4, '_');
        let (Some(time), Some(process), Some(kind), Some(version)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(time) = time.parse() else { continue };
        crashes.push(Crash {
            path: entry.path(),
            time: UNIX_EPOCH + Duration::from_millis(time),
            process: process.into(),
            kind: kind.into(),
            version: version.into(),
            bytes: entry.metadata()?.len(),
        });
    }
    crashes.sort_by_key(|crash| crash.time);
    Ok(crashes)
}

/// The crash files that wait for an answer.
pub fn waiting() -> Result<Vec<Crash>, String> {
    REPORTER.get().map_or(Ok(Vec::new()), |reporter| {
        read(&reporter.crashes).map_err(|error| error.to_string())
    })
}

pub fn send(crashes: &[Crash]) -> Result<(), String> {
    let reporter = REPORTER.get().ok_or("Error reports are not available.")?;
    for crash in crashes {
        let mut envelope = Envelope::new();
        envelope.add_item(Event {
            level: Level::Fatal,
            platform: "native".into(),
            // The version that crashed, which an update may have replaced since.
            release: Some(super::release(&crash.version).into()),
            environment: Some(super::ENVIRONMENT.into()),
            timestamp: crash.time,
            tags: [
                ("process".to_string(), crash.process.clone()),
                ("crash".to_string(), crash.kind.clone()),
            ]
            .into(),
            ..Default::default()
        });
        envelope.add_item(Attachment {
            buffer: std::fs::read(&crash.path).map_err(|error| error.to_string())?,
            filename: "crash.dmp".into(),
            content_type: None,
            ty: Some(AttachmentType::Minidump),
        });
        reporter
            .outbox
            .submit(&envelope, true)
            .map_err(|error| error.to_string())?;
        std::fs::remove_file(&crash.path).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Gives the files a moment to leave, for an application that may crash again right away. What does not leave in
/// time is tried again at the next start.
pub fn deliver() {
    if let Some(reporter) = REPORTER.get() {
        reporter.outbox.flush(Duration::from_secs(10));
    }
}

pub(super) fn delete_all(folder: &Path) -> Result<(), String> {
    delete(&read(folder).map_err(|error| error.to_string())?)
}

pub fn delete(crashes: &[Crash]) -> Result<(), String> {
    for crash in crashes {
        std::fs::remove_file(&crash.path).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
mod capture {
    use std::io::{Read, Write};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use gpui::App;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Diagnostics::Debug::{
        GetThreadContext, MiniDumpNormal, MiniDumpWriteDump, CONTEXT, CONTEXT_FLAGS,
        EXCEPTION_POINTERS, EXCEPTION_RECORD, MINIDUMP_EXCEPTION_INFORMATION,
    };
    use windows::Win32::System::Threading::{
        GetCurrentThreadId, OpenProcess, OpenThread, ResumeThread, SuspendThread,
        PROCESS_ALL_ACCESS, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
    };

    use crate::locked::Locked;

    /// A crash loop must not fill the disk.
    const MAX_WAITING: usize = 5;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    /// Seconds without a sign of life from the interface.
    const HANG_SECONDS: u32 = 10;
    /// Not a Windows code: marks a dump of a process that still ran.
    const HANG_CODE: i32 = 0x4F52_4249;

    static MONITOR: Mutex<Option<Monitor>> = Mutex::new(None);
    static BEATS: AtomicU64 = AtomicU64::new(0);
    static QUITTING: AtomicBool = AtomicBool::new(false);

    /// The helper process. It waits for one request on its input, and ends with this process when none comes.
    struct Monitor {
        child: Child,
        folder: PathBuf,
        process: &'static str,
    }

    impl Monitor {
        fn start(folder: PathBuf, process: &'static str) -> std::io::Result<Self> {
            let child = Command::new(std::env::current_exe()?)
                .arg("--crash-monitor")
                .arg(std::process::id().to_string())
                .arg(process)
                .arg(&folder)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()?;
            Ok(Self {
                child,
                folder,
                process,
            })
        }

        /// Runs in a crashed process: no allocations, and never waits forever. `pointers` is null for a hang.
        fn request(&mut self, pointers: u64, thread: u32) {
            let mut request = [0; 12];
            request[..8].copy_from_slice(&pointers.to_le_bytes());
            request[8..].copy_from_slice(&thread.to_le_bytes());
            let Some(mut input) = self.child.stdin.take() else {
                return;
            };
            if input.write_all(&request).is_err() {
                return;
            }
            for _ in 0..500 {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = self.child.kill();
        }
    }

    pub fn install(folder: PathBuf, process: &'static str) -> Result<(), String> {
        let monitor = Monitor::start(folder, process).map_err(|error| error.to_string())?;
        *MONITOR.locked() = Some(monitor);
        // SAFETY: the closure only writes to a pipe and waits.
        let handler = crash_handler::CrashHandler::attach(unsafe {
            crash_handler::make_crash_event(|crash: &crash_handler::CrashContext| {
                if let Ok(mut monitor) = MONITOR.try_lock() {
                    if let Some(monitor) = monitor.as_mut() {
                        monitor.request(crash.exception_pointers as u64, crash.thread_id);
                    }
                }
                // Windows then handles the crash as it does without this handler.
                crash_handler::CrashEventResult::Handled(false)
            })
        })
        .map_err(|error| error.to_string())?;
        // Dropping it would remove the handler.
        std::mem::forget(handler);
        Ok(())
    }

    /// Called on the interface thread. Reports the first hang of a run, also when the interface recovers.
    pub fn watch_for_hangs(cx: &mut App) {
        if MONITOR.locked().is_none() {
            return;
        }
        // SAFETY: has no preconditions.
        let interface = unsafe { GetCurrentThreadId() };
        cx.spawn(async move |cx| loop {
            BEATS.fetch_add(1, Ordering::Relaxed);
            cx.background_executor().timer(Duration::from_secs(1)).await;
        })
        .detach();
        // Closing outputs and saving may take long.
        cx.on_app_quit(|_| {
            QUITTING.store(true, Ordering::Relaxed);
            std::future::ready(())
        })
        .detach();
        let watcher = std::thread::Builder::new()
            .name("hang-watcher".into())
            .spawn(move || {
                let (mut last, mut silent) = (0, 0);
                // Counts its own ticks, so a computer that slept does not look like a hang.
                while silent < HANG_SECONDS {
                    std::thread::sleep(Duration::from_secs(1));
                    if QUITTING.load(Ordering::Relaxed) {
                        return;
                    }
                    let beats = BEATS.load(Ordering::Relaxed);
                    silent = if beats == last { silent + 1 } else { 0 };
                    last = beats;
                }
                if let Some(monitor) = MONITOR.locked().as_mut() {
                    monitor.request(0, interface);
                    // That helper has ended; a crash may still follow.
                    match Monitor::start(monitor.folder.clone(), monitor.process) {
                        Ok(next) => *monitor = next,
                        Err(error) => eprintln!("[error-reports] {error}"),
                    }
                }
            });
        if let Err(error) = watcher {
            eprintln!("[error-reports] {error}");
        }
    }

    /// Entry of `--crash-monitor <process id> <process> <folder>`.
    pub fn monitor(mut arguments: impl Iterator<Item = String>) -> Result<(), String> {
        let (Some(id), Some(process), Some(folder)) =
            (arguments.next(), arguments.next(), arguments.next())
        else {
            return Err("--crash-monitor requires a process id, a process and a folder.".into());
        };
        let id: u32 = id.parse().map_err(|_| "Invalid process id.")?;
        // SAFETY: opened now, while the process certainly runs, and closed when this process ends.
        let target = unsafe { OpenProcess(PROCESS_ALL_ACCESS, false, id) }
            .map_err(|error| error.to_string())?;
        let mut request = [0; 12];
        if std::io::stdin().read_exact(&mut request).is_err() {
            // The process ended normally.
            return Ok(());
        }
        let (pointers, thread) = request.split_at(8);
        let pointers = u64::from_le_bytes(pointers.try_into().map_err(|_| "Invalid request.")?);
        let thread = u32::from_le_bytes(thread.try_into().map_err(|_| "Invalid request.")?);
        let folder = Path::new(&folder);
        let refused = folder
            .parent()
            .is_some_and(|data| super::super::answer(&data.join("settings.json")) == Some(false));
        if refused
            || super::read(folder)
                .map_err(|error| error.to_string())?
                .len()
                >= MAX_WAITING
        {
            return Ok(());
        }
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let kind = if pointers == 0 { "hang" } else { "crash" };
        let name = format!("{time}_{process}_{kind}_{}", env!("CARGO_PKG_VERSION"));
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        let unfinished = folder.join(format!("{name}.tmp"));
        let written = std::fs::File::create(&unfinished)
            .map_err(|error| error.to_string())
            .and_then(|file| write_dump(&file, target, id, thread, pointers));
        match written {
            Ok(()) => std::fs::rename(&unfinished, folder.join(format!("{name}.dmp"))),
            Err(error) => {
                eprintln!("[error-reports] {error}");
                std::fs::remove_file(&unfinished)
            }
        }
        .map_err(|error| error.to_string())
    }

    /// Windows requires this alignment, which the `windows` crate does not give the type.
    #[repr(align(16))]
    struct Registers(CONTEXT);

    fn write_dump(
        file: &std::fs::File,
        target: HANDLE,
        id: u32,
        thread: u32,
        pointers: u64,
    ) -> Result<(), String> {
        let mut registers = Registers(CONTEXT::default());
        let mut record = EXCEPTION_RECORD {
            ExceptionCode: windows::Win32::Foundation::NTSTATUS(HANG_CODE),
            ..Default::default()
        };
        let mut own = EXCEPTION_POINTERS {
            ExceptionRecord: &mut record,
            ContextRecord: &mut registers.0,
        };
        let crashed = pointers != 0;
        if !crashed {
            // The dump names one thread as the cause: the one that hangs.
            // SAFETY: the thread is resumed on every path, and `registers` is aligned.
            unsafe {
                let handle = OpenThread(
                    THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION | THREAD_SUSPEND_RESUME,
                    false,
                    thread,
                )
                .map_err(|error| error.to_string())?;
                registers.0.ContextFlags = FULL_CONTEXT;
                if SuspendThread(handle) == u32::MAX {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                let read = GetThreadContext(handle, &mut registers.0);
                ResumeThread(handle);
                read.map_err(|error| error.to_string())?;
            }
        }
        let cause = MINIDUMP_EXCEPTION_INFORMATION {
            ThreadId: thread,
            ExceptionPointers: if crashed {
                pointers as *mut EXCEPTION_POINTERS
            } else {
                &mut own
            },
            ClientPointers: crashed.into(),
        };
        // SAFETY: the crashed process waits for this process, so its pointers stay valid.
        unsafe {
            MiniDumpWriteDump(
                target,
                id,
                HANDLE(file.as_raw_handle()),
                MiniDumpNormal,
                Some(&cause),
                None,
                None,
            )
        }
        .map_err(|error| error.to_string())
    }

    #[cfg(target_arch = "x86_64")]
    const FULL_CONTEXT: CONTEXT_FLAGS =
        windows::Win32::System::Diagnostics::Debug::CONTEXT_FULL_AMD64;
    #[cfg(target_arch = "aarch64")]
    const FULL_CONTEXT: CONTEXT_FLAGS =
        windows::Win32::System::Diagnostics::Debug::CONTEXT_FULL_ARM64;
}

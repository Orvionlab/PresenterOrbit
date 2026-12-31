//! Records every panic in the host diagnostics log and on stderr before the default behavior runs.
//! Error reports get the panic from here too.
//! The output process installs this hook too, so a panic there is recorded as well. A panic in the UI process
//! no longer ends program output.

use orbit_host::{diagnostics::LogLevel, Host};
use std::panic::{self, PanicHookInfo};

fn payload_text<'a>(info: &'a PanicHookInfo<'_>) -> &'a str {
    let payload = info.payload();
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-text panic payload")
}

fn describe(info: &PanicHookInfo<'_>) -> String {
    let message = payload_text(info);
    let location = info
        .location()
        .map_or_else(|| "unknown location".to_string(), ToString::to_string);
    let thread = std::thread::current();
    format!(
        "thread '{}' panicked at {location}: {message}",
        thread.name().unwrap_or("<unnamed>")
    )
}

pub fn install(host: Host) {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let message = describe(info);
        eprintln!("[panic] {message}");
        orbit_host::record_diagnostic(&host, "panic", LogLevel::Error, "app", Some(&message));
        crate::error_reports::report_panic(info, payload_text(info));
        previous(info);
    }));
}

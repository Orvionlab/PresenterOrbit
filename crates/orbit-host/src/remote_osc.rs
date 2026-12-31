//! OSC trigger input over UDP. Each press is emitted as `osc-message`; the UI resolves its trigger binding.

use crate::{diagnostics::LogLevel, record_diagnostic, trigger_bindings::valid_osc_address, Host};
use serde_json::json;
use std::{
    io::ErrorKind,
    net::UdpSocket,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const TICK: Duration = Duration::from_millis(100);
const MAX_DATAGRAM: usize = 65_535;
const MAX_BUNDLE_DEPTH: usize = 8;

struct Listener {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct OscServer {
    listener: Option<Listener>,
    pub(super) error: Option<String>,
}

impl OscServer {
    /// Listens on `port`, or stops without one. A failure is kept in `error`, so a port that is in use
    /// cannot prevent the workspace from opening.
    pub(super) fn configure(&mut self, port: Option<u16>, app: &Host) {
        if port.is_some() && port == self.listener.as_ref().map(|listener| listener.port) {
            return;
        }
        self.stop();
        self.error = port.and_then(|port| self.start(port, app.clone()).err());
        if let Some(error) = &self.error {
            record_diagnostic(app, "osc-input", LogLevel::Error, "remote", Some(error));
        } else if let Some(port) = port {
            let message = format!("OSC listens on UDP port {port}.");
            record_diagnostic(app, "osc-input", LogLevel::Info, "remote", Some(&message));
        }
    }

    fn start(&mut self, port: u16, app: Host) -> Result<(), String> {
        let failed = |error| format!("OSC could not listen on UDP port {port}: {error}");
        let socket = UdpSocket::bind(("0.0.0.0", port)).map_err(failed)?;
        socket.set_read_timeout(Some(TICK)).map_err(failed)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("orbit-osc".into())
            .spawn(move || listen(&socket, &app, &stopped))
            .map_err(failed)?;
        self.listener = Some(Listener { port, stop, thread });
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.stop.store(true, Ordering::Release);
            let _ = listener.thread.join();
        }
    }
}

impl Drop for OscServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn listen(socket: &UdpSocket, app: &Host, stop: &AtomicBool) {
    let mut buffer = vec![0; MAX_DATAGRAM];
    let mut silent = true;
    while !stop.load(Ordering::Acquire) {
        match socket.recv_from(&mut buffer) {
            Ok((length, sender)) => {
                let from = sender.ip().to_string();
                // Only the first packet: a fader sends hundreds of messages per second.
                if std::mem::take(&mut silent) {
                    let message = "The first OSC packet since the listener started has arrived.";
                    record_diagnostic(app, "osc-input", LogLevel::Info, "remote", Some(message));
                }
                let mut messages = Vec::new();
                // A malformed packet has no sender to answer; what precedes the damage is not run either.
                if read_packet(&buffer[..length], 0, &mut messages).is_none() {
                    let _ = app.emit_to(
                        "main",
                        "trigger-input-ignored",
                        json!({ "source": "osc", "input": "", "from": from, "reason": "malformed" }),
                    );
                    continue;
                }
                for (address, released) in messages {
                    let _ = if released {
                        app.emit_to(
                            "main",
                            "trigger-input-ignored",
                            json!({ "source": "osc", "input": address, "from": from, "reason": "released" }),
                        )
                    } else {
                        app.emit_to(
                            "main",
                            "osc-message",
                            json!({ "address": address, "from": from }),
                        )
                    };
                }
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => thread::sleep(TICK),
        }
    }
}

/// Collects the addresses of a packet, or `None` when it is malformed. A first argument of zero or false marks the
/// release of a button.
/// shortcut: bundle time tags are ignored and run at once, schedule them if a sender relies on future times.
fn read_packet(packet: &[u8], depth: usize, messages: &mut Vec<(String, bool)>) -> Option<()> {
    if !packet.len().is_multiple_of(4) {
        return None;
    }
    if let Some(elements) = packet.strip_prefix(b"#bundle\0") {
        if depth == MAX_BUNDLE_DEPTH {
            return None;
        }
        let mut rest = elements.get(8..)?;
        while !rest.is_empty() {
            let (size, tail) = rest.split_first_chunk::<4>()?;
            let (element, tail) = tail.split_at_checked(u32::from_be_bytes(*size) as usize)?;
            read_packet(element, depth + 1, messages)?;
            rest = tail;
        }
        return Some(());
    }
    let (address, rest) = padded_string(packet)?;
    if !valid_osc_address(address) {
        return None;
    }
    // Older senders omit the type tags.
    let released = if rest.is_empty() {
        false
    } else {
        let (tags, arguments) = padded_string(rest)?;
        read_arguments(tags.strip_prefix(',')?, arguments)?
    };
    messages.push((address.to_string(), released));
    Some(())
}

/// Only the first tag controls release, but every argument must be well formed.
fn read_arguments(tags: &str, mut rest: &[u8]) -> Option<bool> {
    let mut arrays = 0_usize;
    let mut released = false;
    for (index, tag) in tags.bytes().enumerate() {
        if index == 0 {
            released = match tag {
                b'i' => i32::from_be_bytes(*rest.first_chunk()?) == 0,
                b'f' => f32::from_be_bytes(*rest.first_chunk()?) == 0.0,
                b'h' => i64::from_be_bytes(*rest.first_chunk()?) == 0,
                b'd' => f64::from_be_bytes(*rest.first_chunk()?) == 0.0,
                b'F' => true,
                _ => false,
            };
        }
        match tag {
            b'i' | b'f' | b'r' | b'm' => rest = rest.get(4..)?,
            b'h' | b'd' | b't' => rest = rest.get(8..)?,
            b'c' => {
                let (character, tail) = rest.split_first_chunk::<4>()?;
                if u32::from_be_bytes(*character) > 127 {
                    return None;
                }
                rest = tail;
            }
            b's' | b'S' => rest = padded_string(rest)?.1,
            b'b' => {
                let (size, tail) = rest.split_first_chunk::<4>()?;
                let length = usize::try_from(i32::from_be_bytes(*size)).ok()?;
                rest = after_padding(tail, length)?;
            }
            b'T' | b'F' | b'N' | b'I' => {}
            b'[' => arrays += 1,
            b']' => arrays = arrays.checked_sub(1)?,
            _ => return None,
        }
    }
    (arrays == 0 && rest.is_empty()).then_some(released)
}

/// An OSC string ends in a zero byte and is padded to a multiple of four bytes.
fn padded_string(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let end = bytes.iter().position(|byte| *byte == 0)?;
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    Some((text, after_padding(bytes, end + 1)?))
}

fn after_padding(bytes: &[u8], length: usize) -> Option<&[u8]> {
    let (padded, rest) = bytes.split_at_checked(length.checked_next_multiple_of(4)?)?;
    padded[length..]
        .iter()
        .all(|byte| *byte == 0)
        .then_some(rest)
}

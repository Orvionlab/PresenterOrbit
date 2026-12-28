//! OSC trigger input over UDP. Each press is emitted as `osc-message`; the UI resolves its trigger binding.

use crate::Host;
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
    while !stop.load(Ordering::Acquire) {
        match socket.recv_from(&mut buffer) {
            Ok((length, _)) => {
                let mut addresses = Vec::new();
                // A malformed packet has no sender to answer; what precedes the damage is not run either.
                if presses(&buffer[..length], 0, &mut addresses).is_some() {
                    for address in addresses {
                        let _ = app.emit_to("main", "osc-message", json!({ "address": address }));
                    }
                }
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => thread::sleep(TICK),
        }
    }
}

/// Collects the addresses of a packet, or `None` when it is malformed. A first argument of zero or false is the
/// release of a button and is left out.
/// shortcut: bundle time tags are ignored and run at once, schedule them if a sender relies on future times.
fn presses(packet: &[u8], depth: usize, addresses: &mut Vec<String>) -> Option<()> {
    if let Some(elements) = packet.strip_prefix(b"#bundle\0") {
        if depth == MAX_BUNDLE_DEPTH {
            return None;
        }
        let mut rest = elements.get(8..)?;
        while !rest.is_empty() {
            let (size, tail) = rest.split_first_chunk::<4>()?;
            let (element, tail) = tail.split_at_checked(u32::from_be_bytes(*size) as usize)?;
            presses(element, depth + 1, addresses)?;
            rest = tail;
        }
        return Some(());
    }
    let (address, rest) = padded_string(packet)?;
    if !address.starts_with('/') {
        return None;
    }
    // Older senders omit the type tags.
    let released = if rest.is_empty() {
        false
    } else {
        let (tags, arguments) = padded_string(rest)?;
        match tags.strip_prefix(',')?.chars().next() {
            Some('i') => i32::from_be_bytes(*arguments.first_chunk()?) == 0,
            Some('f') => f32::from_be_bytes(*arguments.first_chunk()?) == 0.0,
            Some('h') => i64::from_be_bytes(*arguments.first_chunk()?) == 0,
            Some('d') => f64::from_be_bytes(*arguments.first_chunk()?) == 0.0,
            Some('F') => true,
            _ => false,
        }
    };
    if !released {
        addresses.push(address.to_string());
    }
    Some(())
}

/// An OSC string ends in a zero byte and is padded to a multiple of four bytes.
fn padded_string(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let end = bytes.iter().position(|byte| *byte == 0)?;
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    Some((text, bytes.get((end / 4 + 1) * 4..)?))
}

//! Reports on their way to Sentry. Each one is a file until Sentry has answered, so a report survives a missing
//! connection and the end of the process. What is left is tried again at the next start and every ten minutes.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sentry::types::Dsn;
use sentry::{Envelope, Transport};

const RETRY_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// A crash file of some megabytes must also pass a slow connection.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_WAITING: usize = 50;
/// Ends the name of a report that the operator agreed to send, also without an answer about all reports.
const AGREED: &str = "-agreed";

pub struct Outbox {
    folder: PathBuf,
    wake: Sender<Option<Sender<()>>>,
}

struct Courier {
    folder: PathBuf,
    settings: PathBuf,
    agent: ureq::Agent,
    url: String,
    auth: String,
}

impl Outbox {
    pub fn start(dsn: &Dsn, folder: PathBuf, settings: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&folder)?;
        let courier = Courier {
            folder: folder.clone(),
            settings,
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(REQUEST_TIMEOUT))
                .http_status_as_error(false)
                .build()
                .new_agent(),
            url: dsn.envelope_api_url().to_string(),
            auth: dsn
                .to_auth(Some(concat!("presenter-orbit/", env!("CARGO_PKG_VERSION"))))
                .to_string(),
        };
        let (wake, woken) = channel();
        std::thread::Builder::new()
            .name("error-reports".into())
            .spawn(move || courier.run(&woken))?;
        Ok(Self { folder, wake })
    }

    fn save(&self, envelope: &Envelope, agreed: bool) -> std::io::Result<()> {
        if waiting(&self.folder)?.len() >= MAX_WAITING {
            return Ok(());
        }
        let mut bytes = Vec::new();
        envelope.to_writer(&mut bytes)?;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let agreed = if agreed { AGREED } else { "" };
        let name = format!("{time:013}-{}{agreed}", uuid::Uuid::new_v4().simple());
        // The courier may look at the folder at any time and must not find half a report.
        let unfinished = self.folder.join(format!("{name}.tmp"));
        std::fs::write(&unfinished, bytes)?;
        std::fs::rename(unfinished, self.folder.join(format!("{name}.envelope")))
    }
}

impl Outbox {
    /// Writes the file on the calling thread, because that thread may be about to end the process.
    pub fn submit(&self, envelope: &Envelope, agreed: bool) -> std::io::Result<()> {
        self.save(envelope, agreed)?;
        let _ = self.wake.send(None);
        Ok(())
    }
}

impl Transport for Outbox {
    fn send_envelope(&self, envelope: Envelope) {
        if let Err(error) = self.submit(&envelope, false) {
            eprintln!("[error-reports] {error}");
        }
    }

    fn flush(&self, timeout: Duration) -> bool {
        let (done, finished) = channel();
        self.wake.send(Some(done)).is_ok() && finished.recv_timeout(timeout).is_ok()
    }
}

/// The saved reports, oldest first.
fn waiting(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = std::fs::read_dir(folder)?
        .map(|entry| Ok(entry?.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.retain(|path| path.extension().is_some_and(|kind| kind == "envelope"));
    files.sort();
    Ok(files)
}

impl Courier {
    fn run(&self, woken: &Receiver<Option<Sender<()>>>) {
        loop {
            if let Err(error) = self.deliver() {
                eprintln!("[error-reports] {error}");
            }
            loop {
                match woken.recv_timeout(RETRY_INTERVAL) {
                    // Everything before this request has been tried.
                    Ok(Some(done)) => {
                        let _ = done.send(());
                    }
                    Ok(None) | Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    /// Stops at the first report that does not arrive; the others would not arrive either.
    fn deliver(&self) -> Result<(), String> {
        for path in waiting(&self.folder).map_err(|error| error.to_string())? {
            let agreed = path
                .file_stem()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(AGREED));
            match super::answer(&self.settings).or(agreed.then_some(true)) {
                Some(true) => {
                    let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
                    let mut response = self
                        .agent
                        .post(&self.url)
                        .header("X-Sentry-Auth", &self.auth)
                        .send(&bytes)
                        .map_err(|error| error.to_string())?;
                    // An unread answer spoils the connection for the next report, which then times out.
                    std::io::copy(&mut response.body_mut().as_reader(), &mut std::io::sink())
                        .map_err(|error| error.to_string())?;
                    let status = response.status();
                    if status.is_server_error() || matches!(status.as_u16(), 408 | 429) {
                        return Err(format!("Sentry answered {status}."));
                    }
                }
                // Turned off: what still waits must not leave either.
                Some(false) => {}
                None => continue,
            }
            std::fs::remove_file(&path).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

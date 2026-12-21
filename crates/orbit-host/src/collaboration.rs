//! Encrypted workspace sessions. Only content frames and ephemeral editor updates cross this link.
mod merge;
mod trust;
use trust::Trust;
pub use trust::{change_role, devices, forget, Device, Role};

mod workspace;
pub use workspace::{Link, Mode, Notice, Resolution};
mod replica;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64, Engine};
use iroh::{
    endpoint::{presets, Connection},
    Endpoint, EndpointAddr, RelayMode,
};
pub use replica::{Replica, Selection};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

const PROTOCOL: &[u8] = b"orbit/workspace/2";
pub const PREFIX: &str = "orbit-workspace-v2.";
#[derive(Default)]
pub struct Access {
    pub relay: String,
    pub code: String,
}
const LIMIT: usize = 512 * 1024;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    address: EndpointAddr,
    secret: [u8; 32],
}

enum Event {
    Invitation(String),
    Connected(Box<Identity>),
    Update(Vec<u8>),
    Failed,
}

struct Identity {
    key: [u8; 32],
    address: EndpointAddr,
    peer: iroh::EndpointId,
    port: u16,
    name: String,
}

struct Options {
    ticket: Option<String>,
    access: Access,
    known: Option<Trust>,
    lifetime: Option<Duration>,
    name: String,
}

struct Session {
    events: mpsc::Receiver<Event>,
    outgoing: mpsc::Sender<Vec<u8>>,
}

impl Session {
    fn start(
        options: Options,
        notices: std::sync::mpsc::SyncSender<Notice>,
        cancelled: oneshot::Receiver<()>,
        outgoing: mpsc::Sender<Vec<u8>>,
        receive: mpsc::Receiver<Vec<u8>>,
    ) -> std::io::Result<Self> {
        let (send, events) = mpsc::channel(16);
        std::thread::Builder::new()
            .name("orbit-workspace-network".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                if let Ok(runtime) = result {
                    runtime.block_on(async {
                        tokio::select! {
                            _ = cancelled => (),
                            result = run(options, &send, receive,notices.clone()) => {
                                if let Err(error) = result {
                                    eprintln!("Workspace connection closed: {error}");
                                    let _ = send.send(Event::Failed).await;
                                }
                            }
                        }
                    });
                } else {
                    let _ = send.blocking_send(Event::Failed);
                }
            })?;
        Ok(Self { events, outgoing })
    }
}

fn relay_mode(value: &str) -> Result<RelayMode> {
    match value {
        "" => Ok(RelayMode::Disabled),
        "test" => Ok(RelayMode::Default),
        value if value.starts_with("https://") => Ok(RelayMode::custom([value.parse()?])),
        _ => Err("Invalid workspace relay configuration".into()),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    name: String,
    secret: Option<[u8; 32]>,
    code: String,
}

fn label(name: String) -> Result<String> {
    if name.chars().count() > 63 || name.chars().any(char::is_control) {
        return Err("Invalid device name".into());
    }
    Ok(name)
}

async fn connect(
    endpoint: &Endpoint,
    options: &Options,
    events: &mpsc::Sender<Event>,
) -> Result<(Connection, String)> {
    let known = options.known.as_ref();
    let access = &options.access;
    let dial = if let Some(record) = known {
        (!record.device.hosting).then(|| (record.address.clone(), None))
    } else if let Some(ticket) = &options.ticket {
        let encoded = ticket
            .trim()
            .strip_prefix(PREFIX)
            .ok_or("Invalid invitation")?;
        if encoded.len() > 8192 {
            return Err("Oversized invitation".into());
        }
        let invite: Invite = serde_json::from_slice(&BASE64.decode(encoded)?)?;
        Some((invite.address, Some(invite.secret)))
    } else {
        None
    };
    if let Some((address, secret)) = dial {
        let allowed = relay_mode(&access.relay)?.relay_map();
        if address.relay_urls().any(|url| !allowed.contains(url)) {
            return Err("Relay not configured locally".into());
        }
        let conn = endpoint.connect(address, PROTOCOL).await?;
        let mut auth = conn.open_uni().await?;
        auth.write_all(&serde_json::to_vec(&Proof {
            name: options.name.clone(),
            secret,
            code: access.code.clone(),
        })?)
        .await?;
        auth.finish()?;
        let mut ack = conn.accept_uni().await?;
        let name = label(serde_json::from_slice(&ack.read_to_end(1024).await?)?)?;
        return Ok((conn, name));
    }
    let mut secret = [0; 32];
    if known.is_none() {
        getrandom::fill(&mut secret).map_err(|_| "Could not generate invitation")?;
        if !access.relay.is_empty() {
            timeout(Duration::from_secs(20), endpoint.online()).await?;
        }
        let address = endpoint.addr();
        if address.addrs.is_empty() {
            return Err("No network addresses".into());
        }
        let encoded = BASE64.encode(serde_json::to_vec(&Invite { address, secret })?);
        events
            .send(Event::Invitation(format!("{PREFIX}{encoded}")))
            .await?;
    }
    let mut attempts = 0;
    loop {
        let incoming = endpoint.accept().await.ok_or("Endpoint closed")?;
        let attempt = async {
            let conn = incoming.await.ok()?;
            if known.is_some_and(|record| record.device.peer != conn.remote_id()) {
                return None;
            }
            let mut auth = conn.accept_uni().await.ok()?;
            let proof: Proof = serde_json::from_slice(&auth.read_to_end(4096).await.ok()?).ok()?;
            if known.is_none() && (proof.secret != Some(secret) || proof.code != access.code) {
                return None;
            }
            Some((conn, label(proof.name).ok()?))
        };
        if let Ok(Some((conn, name))) = timeout(Duration::from_secs(5), attempt).await {
            let mut ack = conn.open_uni().await?;
            ack.write_all(&serde_json::to_vec(&options.name)?).await?;
            ack.finish()?;
            return Ok((conn, name));
        }
        attempts += 1;
        if known.is_none() && attempts >= 5 {
            return Err("Too many failed pairing attempts".into());
        }
    }
}

async fn run(
    options: Options,
    events: &mpsc::Sender<Event>,
    mut outgoing: mpsc::Receiver<Vec<u8>>,
    notices: std::sync::mpsc::SyncSender<Notice>,
) -> Result<()> {
    let host = options
        .known
        .as_ref()
        .map_or(options.ticket.is_none(), |record| record.device.hosting);
    let mut builder = Endpoint::builder(presets::Minimal)
        .relay_mode(relay_mode(&options.access.relay)?)
        .alpns(vec![PROTOCOL.to_vec()]);
    if let Some(record) = &options.known {
        builder = builder.secret_key(iroh::SecretKey::from_bytes(&record.key));
        if host {
            builder = builder.bind_addr(std::net::SocketAddr::from(([0, 0, 0, 0], record.port)))?;
        }
    }
    let endpoint = builder.bind().await?;
    let (conn, name) = timeout(
        Duration::from_secs(if host { 300 } else { 30 }),
        connect(&endpoint, &options, events),
    )
    .await??;
    let lifetime = if let Some(record) = &options.known {
        let now = trust::now()?;
        if record.device.expired() {
            return Err("Access expired".into());
        }
        record
            .device
            .expires
            .map(|end| Duration::from_secs(end.saturating_sub(now)))
    } else {
        options.lifetime
    };
    let address = if host {
        endpoint.addr()
    } else if let Some(record) = &options.known {
        record.address.clone()
    } else {
        let ticket = options.ticket.as_ref().ok_or("Missing invitation")?;
        let encoded = ticket
            .trim()
            .strip_prefix(PREFIX)
            .ok_or("Invalid invitation")?;
        serde_json::from_slice::<Invite>(&BASE64.decode(encoded)?)?.address
    };
    let port = endpoint
        .bound_sockets()
        .into_iter()
        .find(|socket| socket.is_ipv4())
        .ok_or("Missing IPv4 socket")?
        .port();
    events
        .send(Event::Connected(Box::new(Identity {
            key: endpoint.secret_key().to_bytes(),
            peer: conn.remote_id(),
            name,
            address,
            port,
        })))
        .await?;
    let write = async {
        let mut send = conn.open_uni().await?;
        while let Some(bytes) = outgoing.recv().await {
            send.write_all(&(bytes.len() as u32).to_be_bytes()).await?;
            send.write_all(&bytes).await?;
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    };
    let read = async {
        let mut recv = conn.accept_uni().await?;
        loop {
            let mut header = [0; 4];
            recv.read_exact(&mut header).await?;
            let size = u32::from_be_bytes(header) as usize;
            if !(1..=LIMIT).contains(&size) {
                return Err("Invalid frame size".into());
            }
            let mut bytes = vec![0; size];
            recv.read_exact(&mut bytes).await?;
            match bytes.first() {
                Some(0) => events.send(Event::Update(bytes[1..].to_vec())).await?,
                Some(1) if size > 1 => notices.try_send(Notice::Text(bytes[1..].to_vec()))?,
                _ => return Err("Invalid workspace channel".into()),
            }
        }
    };
    let expiry = async move {
        match lifetime {
            Some(duration) => tokio::time::sleep(duration).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! { result = write => result, result = read => result, _=expiry=>Err("Workspace access expired".into()) }
}

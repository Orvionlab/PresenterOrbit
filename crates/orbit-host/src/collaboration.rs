//! Encrypted workspace sessions. Only content frames and ephemeral editor updates cross this link.
mod code;
mod merge;
mod trust;
use trust::Trust;
pub use trust::{change_role, devices, forget, Device, Role};

mod workspace;
pub use workspace::{joined, Link, Mode, Notice, Resolution};
mod replica;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64, Engine};
use iroh::{
    dns::{BoxIter, DnsError, DnsResolver, Resolver, TxtRecordData},
    endpoint::{presets, Connection},
    Endpoint, EndpointAddr, RelayMode,
};
pub use replica::{Replica, Selection};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

const PROTOCOL: &[u8] = b"orbit/workspace/3";
const PREFIX: &str = "orbit-workspace-v2.";

/// What the other person needs to join: a short code, and a long text that also works without the services
/// the code depends on.
#[derive(Clone)]
pub struct Invitation {
    pub ticket: String,
    pub code: Option<String>,
}

/// Whether the text can be an invitation, as a code or in its long form.
pub fn is_invitation(text: &str) -> bool {
    code::digits(text).is_some() || (text.trim().starts_with(PREFIX) && text.len() < 8250)
}

/// The shortest password that can protect an invitation.
pub const MIN_PASSWORD: usize = 4;

/// How a new connection is made.
#[derive(Default)]
pub struct Access {
    /// Empty for a direct connection, `test` for the public relays, or the address of a relay.
    pub relay: String,
    /// Set by the sender for one invitation; the other person needs it as well as the code or long text.
    pub password: String,
}

const LIMIT: usize = 512 * 1024;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    address: EndpointAddr,
    secret: [u8; 32],
}

impl Invite {
    fn parse(ticket: &str) -> Result<Self> {
        let encoded = ticket
            .trim()
            .strip_prefix(PREFIX)
            .ok_or("Invalid invitation")?;
        if encoded.len() > 8192 {
            return Err("Oversized invitation".into());
        }
        Ok(serde_json::from_slice(&BASE64.decode(encoded)?)?)
    }

    /// The relay the sender chose, so the other person does not have to.
    fn relay(&self) -> String {
        let public = RelayMode::Default.relay_map();
        match self.address.relay_urls().next() {
            None => String::new(),
            Some(url) if public.contains(url) => "test".into(),
            Some(url) => url.to_string(),
        }
    }
}

enum Event {
    Invitation(Invitation),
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
    relay: String,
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

type Lookup<T> = std::pin::Pin<
    Box<dyn std::future::Future<Output = std::result::Result<BoxIter<T>, DnsError>> + Send>,
>;

/// Resolves relay names through the operating system. iroh's own resolver sends DNS queries to the servers
/// of every network adapter, which a VPN on this computer can block.
#[derive(Debug)]
struct SystemDns;

impl SystemDns {
    fn lookup<T: Send + 'static>(host: String, pick: fn(IpAddr) -> Option<T>) -> Lookup<T> {
        Box::pin(async move {
            let name = host.clone();
            let found = tokio::task::spawn_blocking(move || (name.as_str(), 0).to_socket_addrs())
                .await
                .unwrap_or_else(|error| Err(std::io::Error::other(error)));
            // iroh reports an empty answer as a failed lookup.
            let addresses: Vec<T> = match found {
                Ok(addresses) => addresses.filter_map(|address| pick(address.ip())).collect(),
                Err(error) => {
                    eprintln!("Could not resolve the workspace relay {host}: {error}");
                    Vec::new()
                }
            };
            Ok(Box::new(addresses.into_iter()) as BoxIter<T>)
        })
    }
}

impl Resolver for SystemDns {
    fn lookup_ipv4(&self, host: String) -> Lookup<Ipv4Addr> {
        Self::lookup(host, |address| match address {
            IpAddr::V4(address) => Some(address),
            IpAddr::V6(_) => None,
        })
    }
    fn lookup_ipv6(&self, host: String) -> Lookup<Ipv6Addr> {
        Self::lookup(host, |address| match address {
            IpAddr::V6(address) => Some(address),
            IpAddr::V4(_) => None,
        })
    }
    /// Only address lookup services use TXT records, and none is configured.
    fn lookup_txt(&self, _: String) -> Lookup<TxtRecordData> {
        Box::pin(async { Ok(Box::new(std::iter::empty()) as BoxIter<TxtRecordData>) })
    }
    fn clear_cache(&self) {}
    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(Self)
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
    password: String,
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
    let dial = if let Some(record) = known {
        (!record.device.hosting).then(|| (record.address.clone(), None))
    } else if let Some(ticket) = &options.ticket {
        let invite = Invite::parse(ticket)?;
        Some((invite.address, Some(invite.secret)))
    } else {
        None
    };
    if let Some((address, secret)) = dial {
        let allowed = relay_mode(&options.access.relay)?.relay_map();
        if address.relay_urls().any(|url| !allowed.contains(url)) {
            return Err("Relay not configured locally".into());
        }
        let conn = endpoint.connect(address, PROTOCOL).await?;
        let mut auth = conn.open_uni().await?;
        auth.write_all(&serde_json::to_vec(&Proof {
            name: options.name.clone(),
            secret,
            password: options.access.password.clone(),
        })?)
        .await?;
        auth.finish()?;
        let mut ack = conn.accept_uni().await?;
        let name = label(serde_json::from_slice(&ack.read_to_end(1024).await?)?)?;
        return Ok((conn, name));
    }
    if known.is_some() {
        return admit(endpoint, options, None).await;
    }
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).map_err(|_| "Could not generate invitation")?;
    let (online, meeting) = tokio::join!(
        async {
            if options.access.relay.is_empty() {
                return Ok(());
            }
            timeout(Duration::from_secs(20), endpoint.online()).await
        },
        code::Meeting::open(&options.access)
    );
    online?;
    // The long invitation also works without a meeting point.
    let meeting = meeting
        .inspect_err(|error| eprintln!("No code for this workspace invitation: {error}"))
        .ok();
    let address = endpoint.addr();
    if address.addrs.is_empty() {
        return Err("No network addresses".into());
    }
    let encoded = BASE64.encode(serde_json::to_vec(&Invite { address, secret })?);
    let ticket = format!("{PREFIX}{encoded}");
    events
        .send(Event::Invitation(Invitation {
            ticket: ticket.clone(),
            code: meeting.as_ref().map(|meeting| meeting.code.clone()),
        }))
        .await?;
    let hand_over = async {
        if let Some(meeting) = meeting {
            meeting.serve(&ticket).await?;
        }
        std::future::pending::<Result<_>>().await
    };
    tokio::select! {
        admitted = admit(endpoint, options, Some(secret)) => admitted,
        failed = hand_over => failed,
    }
}

/// Waits for the computer that holds the invitation secret, or for the known device.
async fn admit(
    endpoint: &Endpoint,
    options: &Options,
    secret: Option<[u8; 32]>,
) -> Result<(Connection, String)> {
    let known = options.known.as_ref();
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
            if known.is_none()
                && (proof.secret != secret || proof.password != options.access.password)
            {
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
    mut options: Options,
    events: &mpsc::Sender<Event>,
    mut outgoing: mpsc::Receiver<Vec<u8>>,
    notices: std::sync::mpsc::SyncSender<Notice>,
) -> Result<()> {
    if options.known.is_none() {
        if let Some(text) = &options.ticket {
            let ticket = match code::digits(text) {
                Some(code) => code::redeem(&code, &options.access.password).await?,
                None => text.clone(),
            };
            options.access.relay = Invite::parse(&ticket)?.relay();
            options.ticket = Some(ticket);
        }
    }
    let host = options
        .known
        .as_ref()
        .map_or(options.ticket.is_none(), |record| record.device.hosting);
    let mut builder = Endpoint::builder(presets::Minimal)
        .relay_mode(relay_mode(&options.access.relay)?)
        .dns_resolver(DnsResolver::custom(SystemDns))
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
        Invite::parse(ticket)?.address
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
            relay: options.access.relay.clone(),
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

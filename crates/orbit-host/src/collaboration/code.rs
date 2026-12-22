//! Nine-digit invitation codes. The first four digits only say where to meet: both computers derive the same
//! meeting endpoint from them, so they are no secret. The last five, together with the
//! password of the invitation, are proven with SPAKE2, bound to the TLS
//! session, before the real invitation is handed over. Someone who takes over the meeting point, or listens in,
//! gets one guess per attempt and learns nothing to test guesses with offline.

use super::{Result, SystemDns};
use iroh::{
    address_lookup::pkarr::{PkarrPublisher, PkarrResolver},
    dns::DnsResolver,
    endpoint::{presets, Connection, Incoming},
    Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey,
};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::time::Duration;
use tokio::time::{sleep, timeout};

const PROTOCOL: &[u8] = b"orbit/workspace-code/1";
const SERVICE: &str = "_orbit-join._udp.local.";
const MEETING_DIGITS: usize = 4;
const DIGITS: usize = 9;
const WRONG_LIMIT: usize = 5;
/// A SPAKE2 message over Ed25519: the side and one group element.
const MESSAGE: usize = 33;
const PROOF: usize = 32;

/// The digits of a typed code, which may be grouped with spaces or dashes.
pub(super) fn digits(text: &str) -> Option<String> {
    let digits: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (digits.len() == DIGITS && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

fn meeting_key(meeting: &str) -> SecretKey {
    let mut hash = Sha256::new();
    hash.update(b"presenter-orbit/workspace-code/1/");
    hash.update(meeting);
    SecretKey::from_bytes(&hash.finalize().into())
}

/// Binding the secret to the TLS session stops a middleman from passing the exchange along.
fn password(conn: &Connection, secret: &str) -> Result<Password> {
    let mut session = [0; 32];
    conn.export_keying_material(&mut session, PROTOCOL, b"")
        .map_err(|_| "Could not bind the code to this connection")?;
    Ok(Password::new([secret.as_bytes(), &session].concat()))
}

fn proof(side: &[u8], key: &[u8]) -> [u8; PROOF] {
    let mut hash = Sha256::new();
    hash.update(side);
    hash.update(key);
    hash.finalize().into()
}

struct Mdns(ServiceDaemon);
impl Drop for Mdns {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

/// The meeting point of one invitation. It closes when the invitation was handed over or guessed at too often.
pub(super) struct Meeting {
    endpoint: Endpoint,
    secret: String,
    pub(super) code: String,
    _mdns: Mdns,
}

impl Meeting {
    pub(super) async fn open(access: &super::Access) -> Result<Self> {
        let relay = access.relay.as_str();
        let mut random = [0; 8];
        getrandom::fill(&mut random).map_err(|_| "Could not generate a code")?;
        // shortcut: two invitations in the world can share a meeting point, add digits when that starts to happen
        let code = format!("{:09}", u64::from_le_bytes(random) % 1_000_000_000);
        let (meeting, secret) = code.split_at(MEETING_DIGITS);
        let mut builder = Endpoint::builder(presets::Minimal)
            .relay_mode(super::relay_mode(relay)?)
            .dns_resolver(DnsResolver::custom(SystemDns))
            .secret_key(meeting_key(meeting))
            .alpns(vec![PROTOCOL.to_vec()]);
        if !relay.is_empty() {
            builder = builder.address_lookup(PkarrPublisher::n0_dns());
        }
        let endpoint = builder.bind().await?;
        let port = endpoint
            .bound_sockets()
            .into_iter()
            .find(|socket| socket.is_ipv4())
            .ok_or("Missing IPv4 socket")?
            .port();
        let mdns = Mdns(ServiceDaemon::new()?);
        let service = ServiceInfo::new(
            SERVICE,
            meeting,
            &format!("orbit-join-{meeting}.local."),
            "",
            port,
            None,
        )?;
        mdns.0.register(service.enable_addr_auto())?;
        if !relay.is_empty() {
            timeout(Duration::from_secs(20), endpoint.online()).await?;
        }
        Ok(Self {
            endpoint,
            secret: format!("{secret}{}", access.password),
            _mdns: mdns,
            code,
        })
    }

    /// Hands the invitation to the first computer that proves the code.
    pub(super) async fn serve(self, ticket: &str) -> Result<()> {
        let mut wrong = 0;
        loop {
            let incoming = self.endpoint.accept().await.ok_or("Endpoint closed")?;
            let answer = timeout(Duration::from_secs(10), self.answer(incoming, ticket)).await;
            match answer {
                Ok(Ok(true)) => return Ok(()),
                Ok(Ok(false)) => wrong += 1,
                // An exchange that broke off proved nothing and gave nothing away.
                Ok(Err(_)) | Err(_) => {}
            }
            if wrong >= WRONG_LIMIT {
                return Err("Too many wrong codes".into());
            }
        }
    }

    async fn answer(&self, incoming: Incoming, ticket: &str) -> Result<bool> {
        let conn = incoming.await?;
        let (mut send, mut recv) = conn.accept_bi().await?;
        let mut theirs = [0; MESSAGE];
        recv.read_exact(&mut theirs).await?;
        let (state, ours) = Spake2::<Ed25519Group>::start_b(
            &password(&conn, &self.secret)?,
            &Identity::new(b"guest"),
            &Identity::new(b"host"),
        );
        send.write_all(&ours).await?;
        let key = state.finish(&theirs).map_err(|_| "Invalid code exchange")?;
        let mut claimed = [0; PROOF];
        recv.read_exact(&mut claimed).await?;
        if claimed != proof(b"guest", &key) {
            return Ok(false);
        }
        send.write_all(&proof(b"host", &key)).await?;
        send.write_all(ticket.as_bytes()).await?;
        send.finish()?;
        // The guest closes once it has the invitation; dropping the connection sooner could cut it off.
        let _ = timeout(Duration::from_secs(3), conn.closed()).await;
        Ok(true)
    }
}

/// Exchanges a code for the invitation behind it.
pub(super) async fn redeem(code: &str, password: &str) -> Result<String> {
    let (meeting, digits) = code.split_at(MEETING_DIGITS);
    let secret = format!("{digits}{password}");
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Default)
        .dns_resolver(DnsResolver::custom(SystemDns))
        .address_lookup(PkarrResolver::n0_dns())
        .bind()
        .await?;
    let host = meeting_key(meeting).public();
    let conn = timeout(Duration::from_secs(20), async {
        tokio::select! {
            conn = nearby(&endpoint, host, meeting) => conn,
            conn = remote(&endpoint, host) => Ok(conn),
        }
    })
    .await??;
    let ticket = timeout(Duration::from_secs(10), ask(&conn, &secret)).await??;
    conn.close(0u32.into(), b"");
    endpoint.close().await;
    Ok(ticket)
}

/// Meets on the local network.
async fn nearby(endpoint: &Endpoint, host: EndpointId, meeting: &str) -> Result<Connection> {
    let mdns = Mdns(ServiceDaemon::new()?);
    let events = mdns.0.browse(SERVICE)?;
    let name = format!("{meeting}.{SERVICE}");
    loop {
        let service = match events.try_recv() {
            Ok(ServiceEvent::ServiceResolved(service)) => service,
            Ok(_) => continue,
            Err(_) => {
                sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        if !service.get_fullname().eq_ignore_ascii_case(&name) {
            continue;
        }
        let mut address = EndpointAddr::new(host);
        for ip in service.get_addresses_v4() {
            address = address.with_ip_addr((ip, service.get_port()).into());
        }
        if let Ok(conn) = endpoint.connect(address, PROTOCOL).await {
            return Ok(conn);
        }
    }
}

/// Meets through iroh's address service; a new invitation can take a moment to appear there.
async fn remote(endpoint: &Endpoint, host: EndpointId) -> Connection {
    loop {
        if let Ok(conn) = endpoint.connect(host, PROTOCOL).await {
            return conn;
        }
        sleep(Duration::from_secs(1)).await;
    }
}

async fn ask(conn: &Connection, secret: &str) -> Result<String> {
    let (mut send, mut recv) = conn.open_bi().await?;
    let (state, ours) = Spake2::<Ed25519Group>::start_a(
        &password(conn, secret)?,
        &Identity::new(b"guest"),
        &Identity::new(b"host"),
    );
    send.write_all(&ours).await?;
    let mut theirs = [0; MESSAGE];
    recv.read_exact(&mut theirs).await?;
    let key = state.finish(&theirs).map_err(|_| "Invalid code exchange")?;
    send.write_all(&proof(b"guest", &key)).await?;
    send.finish()?;
    let mut claimed = [0; PROOF];
    recv.read_exact(&mut claimed).await?;
    if claimed != proof(b"host", &key) {
        return Err("Wrong code".into());
    }
    Ok(String::from_utf8(recv.read_to_end(9000).await?)?)
}

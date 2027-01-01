use super::{client, read_response, SearchError};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use url::Url;

#[path = "freesound_store.rs"]
mod store;

const ADDRESS: &str = "127.0.0.1:39741";
const REDIRECT: &str = "http://127.0.0.1:39741/freesound/callback";
const AUTHORIZE: &str = "https://freesound.org/apiv2/oauth2/authorize/";
const TOKEN: &str = "https://freesound.org/apiv2/oauth2/access_token/";

#[derive(Clone, Copy)]
pub enum LoginError {
    Configuration,
    Browser,
    Listener,
    TimedOut,
    Denied,
    Exchange,
    Storage,
    Revoked,
    Cancelled,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
}

struct Credentials {
    tokens: Tokens,
    expires: Instant,
    budget: Option<Budget>,
}

#[derive(Deserialize)]
struct Usage {
    current: Counts,
}

#[derive(Deserialize)]
struct Counts {
    burst: Count,
    sustained: Count,
}

#[derive(Deserialize)]
struct Count {
    num: u64,
}

struct Budget {
    checked: Instant,
    remaining: u64,
}

impl Budget {
    fn read(token: &str) -> Result<Self, SearchError> {
        // Freesound's unmetered usage resource includes the preceding minute and 24 hours.
        let bytes = authenticated_get("https://freesound.org/apiv2/usage/?num_days=1", token)?;
        let usage: Usage = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let minute = 60_u64.saturating_sub(usage.current.burst.num);
        let day = 2000_u64.saturating_sub(usage.current.sustained.num);
        Ok(Self {
            checked: Instant::now(),
            remaining: minute.min(day),
        })
    }
}

fn authenticated_get(url: &str, token: &str) -> Result<Vec<u8>, SearchError> {
    let response = client()
        .get(url)
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .map_err(|error| match error {
            ureq::Error::StatusCode(401 | 403) => SearchError::SignedOut,
            ureq::Error::StatusCode(429) => SearchError::RateLimited,
            other => SearchError::Other(other.to_string()),
        })?;
    Ok(read_response(response, 512_000)?)
}

enum State {
    Saved(String),
    Active(Credentials),
}

#[derive(Clone)]
pub struct Session {
    target: String,
    state: Arc<Mutex<Option<State>>>,
    pub(super) search_cache: Arc<Mutex<Option<super::CachedSearch>>>,
}

fn target(host: &crate::Host) -> Result<String, LoginError> {
    let path = host
        .path()
        .app_data_dir()
        .map_err(|_| LoginError::Storage)?;
    let profile = Sha256::digest(path.as_os_str().as_encoded_bytes());
    Ok(format!(
        "Presenter Orbit/Freesound/{}/{profile:x}",
        client_id()?
    ))
}

pub fn restore(host: &crate::Host) -> Result<Option<Session>, LoginError> {
    if client_id().is_err() {
        return Ok(None);
    }
    let target = target(host)?;
    let Some(bytes) = store::read(&target)? else {
        return Ok(None);
    };
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_graphic) {
        return Err(LoginError::Storage);
    }
    let refresh = String::from_utf8(bytes).map_err(|_| LoginError::Storage)?;
    Ok(Some(Session::new(target, State::Saved(refresh))))
}

fn client_id() -> Result<&'static str, LoginError> {
    option_env!("FREESOUND_CLIENT_ID")
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or(LoginError::Configuration)
}

fn random_string() -> Result<String, LoginError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| LoginError::Exchange)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn exchange(fields: &[(&str, &str)]) -> Result<Credentials, LoginError> {
    let response = client()
        .post(TOKEN)
        .send_form(fields.iter().copied())
        .map_err(|error| match error {
            ureq::Error::StatusCode(400 | 401 | 403) => LoginError::Revoked,
            _ => LoginError::Exchange,
        })?;
    let bytes = read_response(response, 32_768).map_err(|_| LoginError::Exchange)?;
    let tokens: Tokens = serde_json::from_slice(&bytes).map_err(|_| LoginError::Exchange)?;
    if tokens.expires_in == 0
        || [&tokens.access_token, &tokens.refresh_token]
            .iter()
            .any(|token| token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()))
    {
        return Err(LoginError::Exchange);
    }
    let expires = Instant::now()
        .checked_add(Duration::from_secs(tokens.expires_in))
        .ok_or(LoginError::Exchange)?;
    Ok(Credentials {
        tokens,
        expires,
        budget: None,
    })
}

impl Session {
    fn new(target: String, state: State) -> Self {
        Self {
            target,
            state: Arc::new(Mutex::new(Some(state))),
            search_cache: Arc::default(),
        }
    }

    pub fn remember(&self) -> Result<(), LoginError> {
        let guard = self.state.lock().map_err(|_| LoginError::Storage)?;
        let Some(State::Active(credentials)) = guard.as_ref() else {
            return Err(LoginError::Storage);
        };
        store::save(&self.target, credentials.tokens.refresh_token.as_bytes())
    }

    pub fn forget(&self) -> Result<(), LoginError> {
        let mut cache = self.search_cache.lock().map_err(|_| LoginError::Storage)?;
        // A refresh in flight must finish before deleting the rotated token.
        let mut state = self.state.lock().map_err(|_| LoginError::Storage)?;
        store::delete(&self.target)?;
        *state = None;
        *cache = None;
        Ok(())
    }

    fn refresh(&self, state: &mut State) -> Result<(), SearchError> {
        let token = match state {
            State::Saved(token) => token.as_str(),
            State::Active(credentials) => {
                if credentials
                    .expires
                    .saturating_duration_since(Instant::now())
                    > Duration::from_secs(30)
                {
                    return Ok(());
                }
                &credentials.tokens.refresh_token
            }
        };
        let mut renewed = exchange(&[
            (
                "client_id",
                client_id().map_err(|_| SearchError::SignedOut)?,
            ),
            ("grant_type", "refresh_token"),
            ("refresh_token", token),
        ])
        .map_err(|error| match error {
            LoginError::Revoked => SearchError::SignedOut,
            _ => SearchError::Refresh,
        })?;
        if let State::Active(previous) = state {
            renewed.budget = previous.budget.take();
        }
        let saved = store::save(&self.target, renewed.tokens.refresh_token.as_bytes());
        *state = State::Active(renewed);
        saved.map_err(|_| SearchError::Storage)
    }

    pub fn username(&self) -> Result<String, SearchError> {
        #[derive(Deserialize)]
        struct Profile {
            username: String,
        }
        let data = self.get("https://freesound.org/apiv2/me/?fields=username")?;
        let profile: Profile = serde_json::from_slice(&data).map_err(|error| error.to_string())?;
        if profile.username.trim().is_empty() || profile.username.contains(char::is_control) {
            return Err(SearchError::Other("Invalid Freesound username.".into()));
        }
        Ok(profile.username)
    }

    pub(super) fn get(&self, url: &str) -> Result<Vec<u8>, SearchError> {
        // Serialize requests across windows so a usage refresh cannot miss a pending request.
        let mut guard = self.state.lock().map_err(|_| SearchError::Storage)?;
        let state = guard.as_mut().ok_or(SearchError::SignedOut)?;
        self.refresh(state)?;
        let State::Active(Credentials { tokens, budget, .. }) = state else {
            return Err(SearchError::Refresh);
        };
        if budget
            .as_ref()
            .is_none_or(|b| b.checked.elapsed() >= Duration::from_secs(60))
        {
            *budget = Some(Budget::read(&tokens.access_token)?);
        }
        let budget = budget.as_mut().ok_or(SearchError::RateLimited)?;
        budget.remaining = budget
            .remaining
            .checked_sub(1)
            .ok_or(SearchError::RateLimited)?;
        let result = authenticated_get(url, &tokens.access_token);
        if matches!(result, Err(SearchError::RateLimited)) {
            budget.remaining = 0;
        }
        result
    }
}

pub fn login(
    host: &crate::Host,
    cancelled: &AtomicBool,
    browser_message: &str,
) -> Result<Session, LoginError> {
    let id = client_id()?;
    let target = target(host)?;
    let state = random_string()?;
    let verifier = random_string()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse(AUTHORIZE).map_err(|_| LoginError::Configuration)?;
    url.query_pairs_mut()
        .append_pair("client_id", id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", REDIRECT)
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");

    let listener = TcpListener::bind(ADDRESS).map_err(|_| LoginError::Listener)?;
    listener
        .set_nonblocking(true)
        .map_err(|_| LoginError::Listener)?;
    if cancelled.load(Ordering::Acquire) {
        return Err(LoginError::Cancelled);
    }
    open::that(url.as_str()).map_err(|_| LoginError::Browser)?;
    let start = Instant::now();
    let code = loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(LoginError::Cancelled);
        }
        if start.elapsed() >= Duration::from_secs(300) {
            return Err(LoginError::TimedOut);
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Some(result) = callback(&mut stream, &state) {
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{browser_message}");
                    break result?;
                }
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(_) => return Err(LoginError::Listener),
        }
    };
    drop(listener);
    if cancelled.load(Ordering::Acquire) {
        return Err(LoginError::Cancelled);
    }
    let credentials = exchange(&[
        ("client_id", id),
        ("grant_type", "authorization_code"),
        ("redirect_uri", REDIRECT),
        ("code", &code),
        ("code_verifier", &verifier),
    ])?;
    Ok(Session::new(target, State::Active(credentials)))
}

// Ignore unrelated requests (including browser probes) without consuming the login attempt.
fn callback(stream: &mut TcpStream, state: &str) -> Option<Result<String, LoginError>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    let mut buffer = [0u8; 8192];
    let mut used = 0;
    let start = Instant::now();
    while !buffer[..used].windows(4).any(|s| s == b"\r\n\r\n") {
        if start.elapsed() >= Duration::from_secs(2) {
            return None;
        }
        let count = stream.read(&mut buffer[used..]).ok()?;
        if count == 0 {
            return None;
        }
        used += count;
    }
    let mut lines = std::str::from_utf8(&buffer[..used]).ok()?.lines();
    let target = lines
        .next()?
        .strip_prefix("GET ")?
        .strip_suffix(" HTTP/1.1")?;
    let mut hosts = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("host").then_some(value.trim())
        });
    if hosts.next()? != ADDRESS || hosts.next().is_some() {
        return None;
    }
    let query = target.strip_prefix("/freesound/callback?")?;
    let mut code = None;
    let mut returned_state = None;
    let mut denied = false;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "code" if code.is_none() && !value.is_empty() => code = Some(value.into_owned()),
            "state" if returned_state.is_none() => returned_state = Some(value),
            "error" if !denied => denied = true,
            "state" | "code" | "error" => return None,
            _ => {}
        }
    }
    if returned_state.as_deref() != Some(state) {
        return None;
    }
    match (code, denied) {
        (Some(code), false) => Some(Ok(code)),
        (None, true) => Some(Err(LoginError::Denied)),
        _ => None,
    }
}

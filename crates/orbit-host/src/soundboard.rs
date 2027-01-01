use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::Write,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use url::Url;

#[path = "freesound.rs"]
pub mod oauth;

const API: &str = "https://api.lotsofsounds.com/api/v1/sounds/sample";
const FREESOUND: &str = "https://freesound.org/apiv2/search/";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Catalog {
    LotsOfSounds,
    Freesound,
}

pub enum SearchError {
    Refresh,
    Storage,
    SignedOut,
    RateLimited,
    Other(String),
}

impl From<String> for SearchError {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

#[derive(Deserialize)]
struct Response<T> {
    data: T,
}

#[derive(Clone, Deserialize)]
pub struct Sound {
    id: String,
    pub name: String,
    pub duration: f64,
    #[serde(skip)]
    freesound: Option<Credit>,
}

#[derive(Clone)]
struct Credit {
    source: FreesoundCredit,
    preview: Url,
}

#[derive(Deserialize)]
struct SearchResults {
    results: Vec<Recording>,
    next: Option<String>,
}

#[derive(Clone)]
pub struct SearchPage {
    pub sounds: Vec<Sound>,
    pub next_page: Option<u32>,
}

struct CachedSearch {
    query: String,
    updated: Instant,
    results: SearchPage,
}

#[derive(Deserialize)]
struct Recording {
    #[serde(flatten)]
    source: FreesoundCredit,
    duration: f64,
    previews: Previews,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct FreesoundCredit {
    pub id: u64,
    pub name: String,
    pub username: String,
    pub url: String,
    pub license: String,
}

impl FreesoundCredit {
    fn validate(&self) -> Result<(), String> {
        let url = Url::parse(&self.url).map_err(|error| error.to_string())?;
        if self.id == 0
            || [&self.name, &self.username]
                .iter()
                .any(|text| text.trim().is_empty() || text.contains(char::is_control))
            || !matches!(
                self.license.as_str(),
                "https://creativecommons.org/publicdomain/zero/1.0/"
                    | "http://creativecommons.org/publicdomain/zero/1.0/"
            )
            || url.origin().ascii_serialization() != "https://freesound.org"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.path().starts_with("/people/")
            || !url.path().ends_with(&format!("/sounds/{}/", self.id))
        {
            return Err("Invalid Freesound attribution or license.".into());
        }
        Ok(())
    }

    pub fn from_media(value: &Value) -> Result<Self, String> {
        let credit = Self::deserialize(value).map_err(|error| error.to_string())?;
        credit.validate()?;
        Ok(credit)
    }
}

#[derive(Deserialize)]
struct Previews {
    #[serde(rename = "preview-hq-mp3")]
    mp3: String,
}

#[derive(Deserialize)]
struct Stream {
    id: String,
    stream_url: String,
}

pub struct Clip {
    file: tempfile::NamedTempFile,
    sound: Sound,
}

fn client() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .max_redirects(0)
        .user_agent(concat!("Presenter Orbit/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

fn request(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let response = client().get(url).call().map_err(|e| e.to_string())?;
    read_response(response, limit)
}

fn read_response(
    mut response: ureq::http::Response<ureq::Body>,
    limit: u64,
) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(response.status().to_string());
    }
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

fn metadata<T: serde::de::DeserializeOwned>(url: &str) -> Result<T, String> {
    serde_json::from_slice::<Response<T>>(&request(url, 512_000)?)
        .map(|r| r.data)
        .map_err(|e| e.to_string())
}

fn freesound(query: &str, page: u32, session: &oauth::Session) -> Result<SearchPage, SearchError> {
    let mut url = Url::parse(FREESOUND).map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("query", query)
        .append_pair(
            "filter",
            r#"license:"Creative Commons 0" duration:[0.1 TO 30] is_explicit:false"#,
        )
        .append_pair("fields", "id,name,username,url,duration,license,previews")
        .append_pair("page_size", "24")
        .append_pair("page", &page.to_string())
        .append_pair(
            "sort",
            if query.is_empty() {
                "downloads_desc"
            } else {
                "score"
            },
        );
    let data = session.get(url.as_str())?;
    let response: SearchResults = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    // Keep authenticated requests on the fixed API endpoint, never follow returned links.
    let next_page = response.next.and_then(|_| page.checked_add(1));
    let sounds = response
        .results
        .into_iter()
        .map(|recording| {
            let preview = Url::parse(&recording.previews.mp3).map_err(|e| e.to_string())?;
            recording.source.validate()?;
            if !(0.1..=30.).contains(&recording.duration)
                || preview.origin().ascii_serialization() != "https://cdn.freesound.org"
                || !preview.path().starts_with("/previews/")
                || !preview.path().ends_with("-hq.mp3")
            {
                return Err(SearchError::Other(
                    "Invalid Freesound recording or license.".into(),
                ));
            }
            Ok(Sound {
                id: format!("freesound-{}", recording.source.id),
                name: recording.source.name.clone(),
                duration: recording.duration,
                freesound: Some(Credit {
                    source: recording.source,
                    preview,
                }),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SearchPage { sounds, next_page })
}

pub fn search(
    catalog: Catalog,
    query: &str,
    page: u32,
    session: Option<&oauth::Session>,
) -> Result<SearchPage, SearchError> {
    if page == 0
        || (catalog == Catalog::LotsOfSounds && page != 1)
        || query.len() > 256
        || query.contains(char::is_control)
    {
        return Err(SearchError::Other("Invalid sound search.".into()));
    }
    if catalog == Catalog::LotsOfSounds {
        return validate_page(
            SearchPage {
                sounds: samples(query)?,
                next_page: None,
            },
            12,
        );
    }

    let session = session.ok_or(SearchError::SignedOut)?;
    // Serialize cache misses too: reopening during a request should reuse its result.
    let mut cache = session
        .search_cache
        .lock()
        .map_err(|_| SearchError::Storage)?;
    if let Some(saved) = cache.as_ref().filter(|saved| {
        page == 1 && saved.query == query && saved.updated.elapsed() < Duration::from_secs(30 * 60)
    }) {
        return Ok(saved.results.clone());
    }
    let result = validate_page(freesound(query, page, session)?, 24)?;
    if page == 1 {
        *cache = Some(CachedSearch {
            query: query.to_owned(),
            updated: Instant::now(),
            results: result.clone(),
        });
    } else if let Some(saved) = cache
        .as_mut()
        .filter(|saved| saved.query == query && saved.results.next_page == Some(page))
    {
        saved.results.sounds.extend_from_slice(&result.sounds);
        saved.results.next_page = result.next_page;
        saved.updated = Instant::now();
    }
    Ok(result)
}

fn validate_page(result: SearchPage, limit: usize) -> Result<SearchPage, SearchError> {
    let sounds = &result.sounds;
    if sounds.len() > limit
        || sounds.iter().any(|s| {
            s.name.trim().is_empty() || s.name.contains(char::is_control) || s.duration <= 0.
        })
    {
        return Err(SearchError::Other("Invalid sound metadata.".into()));
    }
    Ok(result)
}

fn samples(query: &str) -> Result<Vec<Sound>, String> {
    let mut url = Url::parse(API).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("limit", "12");
    if !query.is_empty() {
        url.query_pairs_mut().append_pair("q", query);
    }
    let sounds: Vec<Sound> = metadata(url.as_str())?;
    if sounds.iter().any(|s| {
        s.id.is_empty()
            || s.id.len() > 80
            || !s
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }) {
        return Err("Invalid sound metadata.".into());
    }
    Ok(sounds)
}

impl Sound {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn creator(&self) -> Option<&str> {
        self.freesound
            .as_ref()
            .map(|credit| credit.source.username.as_str())
    }

    fn preview_url(&self) -> Result<Url, String> {
        if let Some(credit) = &self.freesound {
            return Ok(credit.preview.clone());
        }
        let stream: Stream = metadata(&format!("{API}/{}/stream", self.id))?;
        let url = Url::parse(&stream.stream_url).map_err(|e| e.to_string())?;
        if stream.id != self.id
            || url.origin().ascii_serialization() != "https://files.lotsofsounds.com"
            || !url.path().starts_with("/sounds/previews/")
            || !url.path().ends_with(".mp3")
        {
            return Err("Invalid preview URL.".into());
        }
        Ok(url)
    }

    pub fn load(&self) -> Result<Clip, String> {
        let bytes = request(self.preview_url()?.as_str(), 12_000_000)?;
        let mut file = tempfile::Builder::new()
            .suffix(".mp3")
            .tempfile()
            .map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        let mut decoder = rodio::Decoder::try_from(file.reopen().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        if decoder.next().is_none() {
            return Err("Empty preview.".into());
        }
        Ok(Clip {
            file,
            sound: self.clone(),
        })
    }
}

impl Clip {
    pub fn play(&self, main: &Value, stopped: &AtomicBool) -> Result<(), String> {
        crate::native_audio::main_audio_target(main).ok_or("Main audio output is disabled.")?;
        let mut audio = crate::PreviewAudio::default();
        if !stopped.load(Ordering::Acquire) {
            audio.play(self.file.path(), main, None, 0., None, false)?;
        }
        while !stopped.load(Ordering::Acquire) && audio.status()["playing"] == true {
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    pub fn media(&self, library: &str) -> Result<Value, String> {
        let path = self.file.path();
        let mut item = json!({
            "id":format!("audio-{}", uuid::Uuid::new_v4()),
            "title": self.sound.name, "libraryId":library, "type":"audio",
            "sourcePath":path, "sourceUrl":crate::file_url(path)?
        });
        if let Value::Object(entry) = &mut item {
            crate::general_settings_options::apply(entry);
        }
        if let Some(credit) = &self.sound.freesound {
            item["freesound"] = json!(credit.source);
        } else {
            item["lotsOfSoundsId"] = json!(self.sound.id);
        }
        Ok(item)
    }
}

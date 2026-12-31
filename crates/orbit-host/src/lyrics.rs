//! Public song search. Results keep their source so a selection can only fetch that site's pages.
use html5ever::tokenizer::{BufferQueue, StartTag, Token, TokenSink, TokenSinkResult, Tokenizer};
use serde_json::Value;
use std::cell::RefCell;
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provider {
    Genius,
    Guitar,
    Letras,
    Lrclib,
}

impl Provider {
    pub const ALL: [Self; 4] = [Self::Genius, Self::Guitar, Self::Letras, Self::Lrclib];
    pub fn name(self) -> &'static str {
        match self {
            Self::Genius => "Genius",
            Self::Guitar => "Ultimate Guitar",
            Self::Letras => "Letras",
            Self::Lrclib => "LRCLIB",
        }
    }

    pub fn source_setting(self) -> &'static str {
        match self {
            Provider::Genius => "lyricsSearchGenius",
            Provider::Guitar => "lyricsSearchUltimateGuitar",
            Provider::Letras => "lyricsSearchLetras",
            Provider::Lrclib => "lyricsSearchLrclib",
        }
    }

    pub fn enabled(settings: &Value) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|p| {
                settings["generalSettings"]
                    .get(p.source_setting())
                    .is_none_or(|value| value == true)
            })
            .collect()
    }

    fn accepts(self, url: &Url) -> bool {
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && match self {
                Self::Genius => {
                    url.host_str() == Some("genius.com") && url.path().ends_with("-lyrics")
                }
                Self::Guitar => {
                    url.host_str() == Some("tabs.ultimate-guitar.com")
                        && url.path().starts_with("/tab/")
                }
                Self::Letras => letras_url(url.as_str()).is_ok(),
                Self::Lrclib => false,
            }
    }

    pub fn search(self, query: &str) -> Result<Vec<Track>, String> {
        let query = query.trim();
        if query.is_empty() || query.len() > 512 || query.chars().any(char::is_control) {
            return Err("Invalid lyric search query.".into());
        }
        let (endpoint, param) = match self {
            Self::Genius => ("https://genius.com/api/search/multi?per_page=5", "q"),
            Self::Guitar => (
                "https://www.ultimate-guitar.com/search.php?type=300",
                "title",
            ),
            Self::Letras => ("https://solr.sscdn.co/letras/m1/", "q"),
            Self::Lrclib => ("https://lrclib.net/api/search", "q"),
        };
        let mut url = Url::parse(endpoint).map_err(|e| e.to_string())?;
        url.query_pairs_mut().append_pair(param, query);
        self.results(&fetch(&url)?)
    }

    fn results(self, body: &str) -> Result<Vec<Track>, String> {
        let data = match self {
            Self::Guitar => store(body)?,
            Self::Letras => json(
                body.trim()
                    .trim_end_matches(';')
                    .strip_prefix("LetrasSug(")
                    .and_then(|s| s.strip_suffix(')'))
                    .ok_or("Invalid Letras response.")?,
            )?,
            _ => json(body)?,
        };
        let rows = match self {
            Self::Genius => {
                let sections = data["response"]["sections"]
                    .as_array()
                    .ok_or("Missing Genius sections.")?;
                let Some(songs) = sections.iter().find(|s| s["type"] == "song") else {
                    return Ok(vec![]);
                };
                &songs["hits"]
            }
            Self::Guitar => &data["store"]["page"]["data"]["results"],
            Self::Letras => &data["response"]["docs"],
            Self::Lrclib => &data,
        }
        .as_array()
        .ok_or("Missing song results.")?;
        let mut tracks = Vec::new();
        for row in rows {
            let (title, artist, link) = match self {
                Self::Genius => {
                    let song = &row["result"];
                    (
                        &song["title"],
                        &song["primary_artist"]["name"],
                        song["url"].as_str().map(str::to_owned),
                    )
                }
                Self::Guitar => {
                    if row["type"] != "Chords" || !row["marketing_type"].is_null() {
                        continue;
                    }
                    (
                        &row["song_name"],
                        &row["artist_name"],
                        row["tab_url"].as_str().map(str::to_owned),
                    )
                }
                Self::Letras => {
                    if !row["id"].as_str().is_some_and(|id| id.starts_with("mus")) {
                        continue;
                    }
                    let (Some(dns), Some(path)) = (row["dns"].as_str(), row["url"].as_str()) else {
                        continue;
                    };
                    (
                        &row["txt"],
                        &row["art"],
                        Some(format!("https://www.letras.mus.br/{dns}/{path}")),
                    )
                }
                Self::Lrclib => (&row["trackName"], &row["artistName"], None),
            };
            let (Some(name), Some(artist)) = (title.as_str(), artist.as_str()) else {
                continue;
            };
            if name.trim().is_empty() {
                continue;
            }
            let content = if self == Self::Lrclib {
                let Some(text) = row["plainLyrics"].as_str().filter(|s| !s.trim().is_empty())
                else {
                    continue;
                };
                Content::Text(text.to_owned())
            } else {
                let Some(url) = link
                    .and_then(|s| Url::parse(&s).ok())
                    .filter(|u| self.accepts(u))
                else {
                    continue;
                };
                Content::Page(url)
            };
            tracks.push(Track {
                provider: self,
                track_name: name.to_owned(),
                artist_name: artist.to_owned(),
                content,
            });
            if self != Self::Lrclib && tracks.len() == 5 {
                break;
            }
        }
        Ok(tracks)
    }
}

#[derive(Clone)]
enum Content {
    Text(String),
    Page(Url),
}
#[derive(Clone)]
pub struct Track {
    pub provider: Provider,
    pub track_name: String,
    pub artist_name: String,
    content: Content,
}

impl Track {
    pub(crate) fn cache_lyrics(&mut self, text: String) {
        self.content = Content::Text(text);
    }

    pub fn lyrics(&self) -> Result<String, String> {
        let body = match &self.content {
            Content::Text(text) => return Ok(text.clone()),
            Content::Page(url) if self.provider == Provider::Letras => letras_page(url)?,
            Content::Page(url) => fetch(url)?,
        };
        let text = if self.provider == Provider::Guitar {
            let data = store(&body)?;
            let raw = data["store"]["page"]["data"]["tab_view"]["wiki_tab"]["content"]
                .as_str()
                .ok_or("Missing chord sheet.")?;
            guitar_text(raw)
        } else {
            parse(&body, self.provider).text
        };
        let text = text.trim();
        if text.is_empty() {
            return Err("No lyrics found on page.".into());
        }
        Ok(text.to_owned())
    }
}

pub type Slide = (String, Option<String>);

// Returns the group and any lyrics behind the tag, as in "[Pre-Chorus] Holy".
fn heading(line: &str) -> Option<(String, &str)> {
    let (label, rest) = match line.strip_prefix('[') {
        Some(tag) => tag.split_once(']')?,
        None => (line.strip_suffix(':')?, ""),
    };
    let label = label
        .split([':', '(', ','])
        .next()?
        .split(" - ")
        .next()?
        .to_lowercase();
    let words = label
        .split_whitespace()
        .filter(|word| !repeat(word) && !matches!(*word, "final" | "last"));
    let label: String = words
        .flat_map(str::chars)
        .filter(|c| c.is_alphanumeric())
        .collect();
    let base = label.trim_end_matches(|c: char| c.is_ascii_digit());
    let suffix = &label[base.len()..];
    let group = match base {
        "verse" | "vers" | "couplet" => "verse",
        "chorus" | "refrein" | "refrain" | "hook" => "chorus",
        "prechorus" | "prerefrein" => "prechorus",
        "bridge" | "brug" => "bridge",
        "intro" => "intro",
        "outro" | "ending" | "slot" => "ending",
        "tag" | "postchorus" => "tag",
        "interlude" | "instrumental" | "solo" | "break" => "interlude",
        "vamp" => "vamp",
        "turnaround" => "turnaround",
        _ => return None,
    };
    let rest = rest.trim();
    let rest = if repeat(rest) { "" } else { rest };
    Some(if suffix.is_empty() {
        (group.to_owned(), rest)
    } else {
        (format!("{group}-{suffix}"), rest)
    })
}

// "x2", "2x" or "(x2)"
fn repeat(word: &str) -> bool {
    let word = word.trim_matches(['(', ')']).to_lowercase();
    word.strip_prefix(['x', '×'])
        .or_else(|| word.strip_suffix(['x', '×']))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Takes a section tag off the start of a slide's text.
pub fn tagged(text: &str) -> (String, Option<String>) {
    let start = text.trim_start();
    let (line, body) = start.split_once('\n').unwrap_or((start, ""));
    match heading(line.trim()) {
        Some((group, "")) => (body.trim_start().to_owned(), Some(group)),
        Some((group, rest)) => (format!("{rest}\n{body}").trim_end().to_owned(), Some(group)),
        None => (text.to_owned(), None),
    }
}

// A blank line splits a slide. After a heading, the group continues until the next heading.
pub fn split(text: &str, limit: usize, auto: bool) -> Vec<Slide> {
    let mut paragraphs = Vec::new();
    let mut lines = Vec::new();
    let mut header = None;
    for line in text.lines().map(str::trim).chain([""]) {
        let next = heading(line);
        if !line.is_empty() && next.is_none() {
            lines.push(line);
            continue;
        }
        if !lines.is_empty() {
            paragraphs.push((header.take(), std::mem::take(&mut lines)));
        }
        if let Some((group, rest)) = next {
            header = Some(group);
            if !rest.is_empty() {
                lines.push(rest);
            }
        }
    }
    let mut counts = std::collections::HashMap::new();
    for (_, lines) in &paragraphs {
        *counts.entry(lines).or_insert(0usize) += 1;
    }
    let mut verse = 0;
    let mut explicit = false;
    let mut slides = Vec::new();
    for (label, lines) in &paragraphs {
        explicit |= label.is_some();
        let mut group = if !auto {
            None
        } else if let Some(id) = label {
            Some(id.clone())
        } else if explicit {
            None
        } else if counts[lines] > 1 {
            Some("chorus".to_owned())
        } else {
            Some("verse".to_owned())
        };
        if let Some(id) = &mut group {
            if id == "verse" {
                verse += 1;
                *id = format!("verse-{verse}");
            } else if let Some(n) = id
                .strip_prefix("verse-")
                .and_then(|n| n.parse::<usize>().ok())
            {
                verse = verse.max(n.min(paragraphs.len()));
            }
        }
        for chunk in lines.chunks(limit) {
            slides.push((chunk.join("\n"), group.take()));
        }
    }
    slides
}

// The creation API numbers sections from one, in order of first appearance.
// Compare entire sections so two choruses sharing just their first slide stay distinct.
pub fn arrangement<T: Clone + Eq + std::hash::Hash>(
    slides: &[(T, Option<String>)],
) -> (Vec<(T, Option<String>)>, Vec<usize>) {
    use std::collections::{HashMap, HashSet};
    let mut master = Vec::new();
    let mut order = Vec::new();
    let mut sections = HashMap::new();
    let mut used = HashSet::new();
    let reserved: HashSet<_> = slides.iter().filter_map(|(_, id)| id.as_deref()).collect();
    for section in slides.chunk_by(|_, next| next.1.is_none()) {
        if let Some(&number) = sections.get(section) {
            order.push(number);
            continue;
        }
        let number = sections.len() + 1;
        sections.insert(section, number);
        order.push(number);
        let start = master.len();
        master.extend_from_slice(section);
        if let Some(id) = &section[0].1 {
            if used.insert(id.clone()) {
                continue;
            }
            // Orbit groups all slides with one ID together, even across intervening groups.
            let family = id.split_once('-').map_or(id.as_str(), |(base, _)| base);
            let mut suffix = 1;
            loop {
                let candidate = format!("{family}-{suffix}");
                if !reserved.contains(candidate.as_str()) && used.insert(candidate.clone()) {
                    master[start].1 = Some(candidate);
                    break;
                }
                suffix += 1;
            }
        }
    }
    (master, order)
}

fn guitar_text(raw: &str) -> String {
    raw.lines()
        .filter_map(|line| {
            let mut line = line.replace("[tab]", "").replace("[/tab]", "");
            let chords = line.contains("[ch]");
            while let Some(start) = line.find("[ch]") {
                let end = line[start..].find("[/ch]")?;
                line.replace_range(start..start + end + 5, "");
            }
            let line = line.trim();
            if chords && !line.chars().any(char::is_alphabetic) {
                None
            } else {
                Some(line.to_owned())
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn letras_url(input: &str) -> Result<Url, String> {
    let url = Url::parse(input).map_err(|e| e.to_string())?;
    let path = url.path().trim_end_matches('/');
    let mut parts = path.split('/').skip(1);
    let valid = |segment: &str| {
        !segment.is_empty()
            && segment
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    };
    if url.scheme() != "https"
        || url.host_str() != Some("www.letras.mus.br")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !parts.next().is_some_and(valid)
        || !parts.next().is_some_and(valid)
        || parts.next().is_some()
    {
        return Err("Invalid Letras song URL.".into());
    }
    Ok(url)
}

pub fn with_letras_profile(
    load: impl FnOnce(&std::path::Path) -> Result<String, String>,
) -> Result<String, String> {
    let profile = tempfile::Builder::new()
        .prefix("orbit-letras-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let result = load(profile.path());
    // WebView2 can hold profile files for a short time after its controller closes.
    #[cfg(windows)]
    for _ in 0..40 {
        match std::fs::remove_dir_all(profile.path()) {
            Ok(()) => return result,
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 145)) => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Err(_) => break,
        }
    }
    if let Err(error) = profile.close() {
        eprintln!("Could not remove temporary Letras profile: {error}");
    }
    result
}

// Letras serves the song document to a browser. Keep its event loop outside GPUI.
fn letras_page(url: &Url) -> Result<String, String> {
    let mut command =
        std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command
        .arg("--letras-song")
        .arg(url.as_str())
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Could not read the Letras song page.".into());
    }
    serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())
}

fn fetch(url: &Url) -> Result<String, String> {
    let mut response = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(12)))
        .max_redirects(0)
        .user_agent(concat!("Presenter Orbit/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
        .get(url.as_str())
        .call()
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(response.status().to_string());
    }
    response
        .body_mut()
        .with_config()
        .limit(5_000_000)
        .read_to_string()
        .map_err(|e| e.to_string())
}
fn json(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}
fn store(html: &str) -> Result<Value, String> {
    json(&parse(html, Provider::Guitar).text)
}

#[derive(Default)]
struct Page {
    depth: usize,
    lyrics: Option<usize>,
    skip: Option<usize>,
    text: String,
}
struct Extract(Provider, RefCell<Page>);
impl TokenSink for Extract {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        use html5ever::tokenizer::states::RawKind;
        let mut page = self.1.borrow_mut();
        let visible = page.lyrics.is_some() && page.skip.is_none();
        match token {
            Token::TagToken(tag) => {
                let start = tag.kind == StartTag;
                let attr = |name: &str| {
                    tag.attrs
                        .iter()
                        .find(|a| a.name.local.as_ref() == name)
                        .map(|a| a.value.as_ref())
                };
                let class = |name: &str| {
                    attr("class").is_some_and(|s| s.split_ascii_whitespace().any(|c| c == name))
                };
                match tag.name.as_ref() {
                    "script" if start => return TokenSinkResult::RawData(RawKind::ScriptData),
                    "style" if start => return TokenSinkResult::RawData(RawKind::Rawtext),
                    "div" if start => {
                        page.depth += 1;
                        if self.0 == Provider::Guitar && class("js-store") {
                            if let Some(data) = attr("data-content") {
                                page.text = data.to_owned();
                            }
                        } else if (self.0 == Provider::Genius
                            && attr("data-lyrics-container") == Some("true"))
                            || (self.0 == Provider::Letras && class("lyric-original"))
                        {
                            page.lyrics = Some(page.depth);
                        } else if visible && attr("data-exclude-from-selection") == Some("true") {
                            page.skip = Some(page.depth);
                        }
                    }
                    "div" => {
                        if page.skip == Some(page.depth) {
                            page.skip = None;
                        }
                        if page.lyrics == Some(page.depth) {
                            page.lyrics = None;
                            page.text.push('\n');
                        }
                        page.depth = page.depth.saturating_sub(1);
                    }
                    "br" if visible && start => page.text.push('\n'),
                    "p" if visible && !start => page.text.push_str("\n\n"),
                    _ => {}
                }
            }
            Token::CharacterTokens(text) if visible => page.text.push_str(&text),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}
fn parse(html: &str, provider: Provider) -> Page {
    let queue = BufferQueue::default();
    queue.push_back(html.into());
    let tokenizer = Tokenizer::new(Extract(provider, RefCell::default()), Default::default());
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer.sink.1.into_inner()
}

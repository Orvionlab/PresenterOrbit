//! The freely redistributable Bible translations of eBible.org.

use crate::bible::{book_order, BiblePackage, Book, Chapter, License, Translation, VerseText};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{Cursor, Read},
    time::Duration,
};

const CATALOG_URL: &str = "https://ebible.org/Scriptures/translations.csv";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_DOWNLOAD_BYTES: u64 = 16 * 1024 * 1024;
const MAX_XML_BYTES: u64 = 64 * 1024 * 1024;
const MAX_XML_DEPTH: usize = 64;
/// The licenses that allow everyone to pass on the text. Other translations stay out of the catalog.
const LICENSES: [(&str, &str); 6] = [
    ("Public Domain", PUBLIC_DOMAIN),
    ("Creative Commons Attribution", "CC BY"),
    ("Creative Commons Attribution Share Alike", "CC BY-SA"),
    ("Creative Commons Attribution No Derivatives", "CC BY-ND"),
    ("Creative Commons Attribution Non-Commercial", "CC BY-NC"),
    (
        "Creative Commons Attribution Non-Commercial No Derivatives",
        "CC BY-NC-ND",
    ),
];
const ZERO_WIDTH_SPACE: char = '\u{200b}';
const PUBLIC_DOMAIN: &str = "Public Domain";
/// USFX elements inside a verse that are not scripture: notes, cross references, headings and figures.
const SKIPPED: [&str; 10] = ["f", "x", "s", "d", "fig", "h", "toc", "id", "rem", "rq"];
/// USFM styles of headings that USFX writes as paragraphs.
const HEADINGS: [&str; 11] = [
    "mt", "ms", "mr", "s", "sr", "r", "d", "sp", "sd", "cl", "cd",
];

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    Bible,
    OldTestament,
    NewTestament,
    Portions,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    /// The ID at eBible.org.
    pub source_id: String,
    pub translation_id: String,
    pub title: String,
    pub language: String,
    pub language_code: String,
    /// The name of the language in the language itself.
    pub native_language: String,
    pub scope: Scope,
    pub apocrypha: bool,
    pub license: String,
    pub copyright: String,
}

/// The available translations, by language; public domain texts come first within a language.
pub fn catalog() -> Result<Vec<Entry>, String> {
    let bytes = get(CATALOG_URL)?;
    let text = String::from_utf8(bytes)
        .map_err(|_| "The Bible catalog is not valid UTF-8.".to_string())?;
    let mut entries = parse_catalog(&text)?;
    entries.sort_by_cached_key(|entry| {
        (
            entry.language.to_lowercase(),
            entry.license != PUBLIC_DOMAIN,
            entry.scope != Scope::Bible,
            entry.title.to_lowercase(),
        )
    });
    Ok(entries)
}

pub(crate) fn download(entry: &Entry) -> Result<BiblePackage, String> {
    if entry.source_id.is_empty()
        || !entry
            .source_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("The Bible catalog entry has an invalid ID.".into());
    }
    let id = &entry.source_id;
    package(
        entry,
        get(&format!("https://ebible.org/Scriptures/{id}_usfx.zip"))?,
    )
}

pub(crate) fn package(entry: &Entry, archive: Vec<u8>) -> Result<BiblePackage, String> {
    let id = &entry.source_id;
    let mut archive = zip::ZipArchive::new(Cursor::new(archive))
        .map_err(|error| format!("The Bible archive is invalid: {error}"))?;
    let names = book_names(&read_entry(&mut archive, "BookNames.xml")?)?;
    let books = parse_usfx(
        &read_entry(&mut archive, &format!("{id}_usfx.xml"))?,
        &names,
        entry.apocrypha,
    )?;
    let notice = (entry.license != PUBLIC_DOMAIN)
        .then(|| format!("{} ({})", entry.copyright, entry.license));
    Ok(BiblePackage::new(
        Translation {
            id: entry.translation_id.clone(),
            name: entry.title.clone(),
            abbreviation: abbreviation(id, &entry.language_code),
            language: entry.language_code.clone(),
            source_url: format!("https://ebible.org/details.php?id={id}"),
            license: License {
                name: entry.license.clone(),
                url: format!("https://ebible.org/{id}/copyright.htm"),
                notice,
            },
        },
        books,
    ))
}

/// The ID without its language prefix, such as LSG for `fraLSG`, when the rest is a name of its own.
fn abbreviation(id: &str, language: &str) -> String {
    id.strip_prefix(language)
        .map(|rest| rest.trim_start_matches(['-', '_']))
        .filter(|rest| {
            rest.len() > 1
                && *rest != "NT"
                && rest.starts_with(|character: char| character.is_ascii_alphabetic())
        })
        .unwrap_or(id)
        .to_uppercase()
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(5)
        .max_redirects_will_error(true)
        .user_agent("Presenter Orbit Bible/1.0")
        .build()
        .new_agent();
    let mut response = agent
        .get(url)
        .call()
        .map_err(|error| format!("eBible.org could not be reached: {error}"))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("eBible.org returned HTTP {status}."));
    }
    response
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD_BYTES)
        .read_to_vec()
        .map_err(|error| format!("The eBible.org download could not be read: {error}"))
}

fn read_entry(
    archive: &mut zip::ZipArchive<Cursor<Vec<u8>>>,
    name: &str,
) -> Result<String, String> {
    let entry = archive
        .by_name(name)
        .map_err(|_| format!("The Bible archive does not contain {name}."))?;
    let mut bytes = Vec::new();
    entry
        .take(MAX_XML_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{name} could not be read: {error}"))?;
    if bytes.len() as u64 > MAX_XML_BYTES {
        return Err(format!("{name} is too large."));
    }
    String::from_utf8(bytes).map_err(|_| format!("{name} is not valid UTF-8."))
}

fn parse_catalog(text: &str) -> Result<Vec<Entry>, String> {
    let mut rows = csv_rows(text.trim_start_matches('\u{feff}')).into_iter();
    let header = rows.next().ok_or("The Bible catalog is empty.")?;
    let column = |name: &str| {
        header
            .iter()
            .position(|entry| entry == name)
            .ok_or_else(|| format!("The Bible catalog has no {name} column."))
    };
    let [id, title, language, native, code, license, copyright] = [
        "translationId",
        "title",
        "languageNameInEnglish",
        "languageName",
        "languageCode",
        "license",
        "Copyright",
    ]
    .map(column);
    let (id, title, language, native, code, license, copyright) =
        (id?, title?, language?, native?, code?, license?, copyright?);
    let [old, new, other] = ["OTbooks", "NTbooks", "DCbooks"].map(column);
    let (old, new, other) = (old?, new?, other?);
    let [shared, available] = ["Redistributable", "downloadable"].map(column);
    let (shared, available) = (shared?, available?);
    let mut entries = Vec::new();
    for row in rows.filter(|row| row.len() == header.len()) {
        let Some((_, license)) = LICENSES.iter().find(|(name, _)| *name == row[license]) else {
            continue;
        };
        let count = |column: usize| row[column].parse::<u32>().unwrap_or(0);
        let (old, new, other) = (count(old), count(new), count(other));
        if row[shared] != "True" || row[available] != "True" || old + new + other == 0 {
            continue;
        }
        let words = |column: usize| row[column].split_whitespace().collect::<Vec<_>>().join(" ");
        entries.push(Entry {
            source_id: row[id].clone(),
            translation_id: row[id].to_lowercase().replace('_', "-"),
            title: words(title),
            language: words(language),
            language_code: row[code].clone(),
            native_language: words(native),
            // Some editions join two books, or count one with the deuterocanon.
            scope: match (old, new) {
                (38.., 27..) => Scope::Bible,
                (38.., 0) => Scope::OldTestament,
                (0, 27..) => Scope::NewTestament,
                _ => Scope::Portions,
            },
            apocrypha: other > 0,
            license: (*license).into(),
            copyright: words(copyright),
        });
    }
    if entries.is_empty() {
        return Err("The Bible catalog lists no translations.".into());
    }
    Ok(entries)
}

fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
    let mut quoted = false;
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '"' if quoted && characters.peek() == Some(&'"') => {
                characters.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                row.push(
                    std::mem::take(&mut field)
                        .trim_end_matches('\r')
                        .to_string(),
                );
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(character),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn document(text: &str) -> Result<roxmltree::Document<'_>, String> {
    roxmltree::Document::parse(text.trim_start_matches('\u{feff}'))
        .map_err(|error| format!("The Bible text is not valid XML: {error}"))
}

/// The names of each book in the language of the translation, the short one first.
fn book_names(text: &str) -> Result<HashMap<String, Vec<String>>, String> {
    Ok(document(text)?
        .descendants()
        .filter(|node| node.has_tag_name("book"))
        .filter_map(|node| {
            let names = ["short", "long"]
                .into_iter()
                .filter_map(|key| node.attribute(key))
                .map(|name| {
                    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
                    name.trim_matches(ZERO_WIDTH_SPACE).to_string()
                })
                .filter(|name| !name.is_empty())
                .collect();
            Some((node.attribute("code")?.to_string(), names))
        })
        .collect())
}

type Verses = BTreeMap<u32, BTreeMap<u32, String>>;

fn parse_usfx(
    text: &str,
    names: &HashMap<String, Vec<String>>,
    apocrypha: bool,
) -> Result<Vec<Book>, String> {
    let document = document(text)?;
    let mut books = Vec::new();
    let mut used = HashSet::new();
    for node in document
        .root_element()
        .children()
        .filter(|node| node.has_tag_name("book"))
    {
        let id = node
            .attribute("id")
            .ok_or("A Bible book has no ID.")?
            .to_string();
        if !apocrypha && book_order(&id).is_none() {
            continue;
        }
        let mut reader = Reader::default();
        reader.read(node, 0)?;
        let chapters = reader
            .verses
            .into_iter()
            .filter_map(|(number, verses)| {
                let verses = verses
                    .into_iter()
                    .map(|(number, text)| VerseText {
                        number,
                        text: text.split_whitespace().collect::<Vec<_>>().join(" "),
                    })
                    // An edition keeps the number of a verse that its source text omits.
                    .filter(|verse| !verse.text.is_empty())
                    .collect::<Vec<_>>();
                (!verses.is_empty()).then_some(Chapter { number, verses })
            })
            .collect::<Vec<_>>();
        // Introductions and glossaries are books without verses.
        if chapters.is_empty() {
            continue;
        }
        let name = names
            .get(&id)
            .into_iter()
            .flatten()
            .find(|name| !used.contains(&name.to_lowercase()))
            .unwrap_or(&id)
            .clone();
        used.insert(name.to_lowercase());
        books.push(Book { id, name, chapters });
    }
    if books.is_empty() {
        return Err("The Bible text contains no verses.".into());
    }
    Ok(books)
}

#[derive(Default)]
struct Reader {
    chapter: u32,
    verse: Option<u32>,
    verses: Verses,
}

impl Reader {
    fn read(&mut self, parent: roxmltree::Node, depth: usize) -> Result<(), String> {
        if depth > MAX_XML_DEPTH {
            return Err("The Bible text is nested too deeply.".into());
        }
        for node in parent.children() {
            if let Some(text) = node.text().filter(|_| node.is_text()) {
                self.push(text);
                continue;
            }
            match node.tag_name().name() {
                "c" => {
                    self.chapter = number(node)?;
                    self.verse = None;
                }
                "v" => self.verse = Some(number(node)?),
                "ve" => self.verse = None,
                tag if SKIPPED.contains(&tag) => {}
                "p" if is_heading(node) => {}
                tag => {
                    if matches!(tag, "p" | "q" | "b" | "table" | "tr" | "tc" | "th") {
                        self.push(" ");
                    }
                    self.read(node, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    fn push(&mut self, text: &str) {
        if let Some(verse) = self.verse {
            self.verses
                .entry(self.chapter)
                .or_default()
                .entry(verse)
                .or_default()
                .push_str(text);
        }
    }
}

/// A heading between two parts of a verse. Some editions start a verse in a heading style.
fn is_heading(node: roxmltree::Node) -> bool {
    node.attribute("sfm")
        .is_some_and(|style| HEADINGS.contains(&style))
        && !node.descendants().any(|child| child.has_tag_name("v"))
}

/// The first number of a chapter or verse ID; joined verses such as `17-18` are stored under their first number.
fn number(node: roxmltree::Node) -> Result<u32, String> {
    let id = node.attribute("id").unwrap_or_default();
    let digits = id
        .find(|character: char| !character.is_ascii_digit())
        .map_or(id, |end| &id[..end]);
    digits
        .parse()
        .map_err(|_| format!("The Bible text has an invalid chapter or verse number {id:?}."))
}

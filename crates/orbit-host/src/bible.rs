use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const PACKAGE_SCHEMA: &str = "presenter-orbit.bible-package";
const PACKAGE_VERSION: u32 = 1;
const MAX_PACKAGE_BYTES: u64 = 20 * 1024 * 1024;
const SEARCH_LIMIT: u32 = 100;
/// Not a `.json` name: every JSON file in the folder is a package.
const ORDER_FILE: &str = "translation-order";
const MAX_PARALLEL_TRANSLATIONS: usize = 8;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct License {
    pub name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Translation {
    pub id: String,
    pub name: String,
    pub abbreviation: String,
    pub language: String,
    pub source_url: String,
    pub license: License,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChapterSummary {
    pub number: u32,
    pub verses: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Testament {
    Old,
    New,
    Other,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BookSummary {
    pub id: String,
    pub name: String,
    pub testament: Testament,
    pub chapters: Vec<ChapterSummary>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Verse {
    pub book_id: String,
    pub book_name: String,
    pub chapter: u32,
    pub verse: u32,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PassageRequest {
    pub translation_ids: Vec<String>,
    pub book_id: String,
    pub chapter_start: u32,
    pub chapter_end: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verse_start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verse_end: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PassageTranslation {
    pub translation: Translation,
    pub verses: Vec<Verse>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Passage {
    pub book_id: String,
    pub book_name: String,
    pub chapter_start: u32,
    pub chapter_end: u32,
    pub verse_start: u32,
    pub verse_end: u32,
    pub reference: String,
    pub translations: Vec<PassageTranslation>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchRequest {
    pub translation_id: String,
    pub query: String,
    pub offset: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchResults {
    pub results: Vec<Verse>,
    pub total: u32,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BiblePackage {
    schema: String,
    version: u32,
    translation: Translation,
    books: Vec<Book>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Book {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) chapters: Vec<Chapter>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Chapter {
    pub(crate) number: u32,
    pub(crate) verses: Vec<VerseText>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct VerseText {
    pub(crate) number: u32,
    pub(crate) text: String,
}

impl BiblePackage {
    pub(crate) fn new(translation: Translation, books: Vec<Book>) -> Self {
        Self {
            schema: PACKAGE_SCHEMA.into(),
            version: PACKAGE_VERSION,
            translation,
            books,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn open(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root)
            .map_err(|error| format!("Bible package folder could not be created: {error}"))?;
        let root = root
            .canonicalize()
            .map_err(|error| format!("Bible package folder could not be resolved: {error}"))?;
        if !root.is_dir() {
            return Err("Bible package path must be a folder.".into());
        }
        Ok(Self { root })
    }

    pub fn list(&self) -> Result<Vec<Translation>, String> {
        let mut translations = Vec::new();
        for entry in fs::read_dir(&self.root)
            .map_err(|error| format!("Bible packages could not be listed: {error}"))?
        {
            let entry =
                entry.map_err(|error| format!("Bible package could not be read: {error}"))?;
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| format!("Bible package could not be inspected: {error}"))?;
            if !metadata.file_type().is_file() {
                return Err("Bible package entries must be regular files.".into());
            }
            let package = read_package(&path)?;
            if path.file_stem().and_then(|value| value.to_str())
                != Some(package.translation.id.as_str())
            {
                return Err("Bible package file name does not match its translation ID.".into());
            }
            translations.push(package.translation);
        }
        let order = self.order()?;
        let position = |id: &str| {
            order
                .iter()
                .position(|entry| entry == id)
                .unwrap_or(order.len())
        };
        translations.sort_by(|left, right| {
            position(&left.id)
                .cmp(&position(&right.id))
                .then(left.name.cmp(&right.name))
                .then(left.id.cmp(&right.id))
        });
        Ok(translations)
    }

    fn order(&self) -> Result<Vec<String>, String> {
        match fs::read(self.root.join(ORDER_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("Bible translation order is invalid: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(format!(
                "Bible translation order could not be read: {error}"
            )),
        }
    }

    pub fn reorder(&self, ids: &[String]) -> Result<Vec<Translation>, String> {
        let installed = self.list()?;
        if ids.len() != installed.len()
            || installed
                .iter()
                .any(|translation| !ids.contains(&translation.id))
        {
            return Err("The order must list every installed Bible translation once.".into());
        }
        let bytes = serde_json::to_vec(ids)
            .map_err(|error| format!("Bible translation order could not be encoded: {error}"))?;
        let temporary = self
            .root
            .join(format!(".{ORDER_FILE}-{}.tmp", uuid::Uuid::new_v4()));
        let result = fs::write(&temporary, bytes)
            .and_then(|()| fs::rename(&temporary, self.root.join(ORDER_FILE)));
        if let Err(error) = result {
            let _ = fs::remove_file(&temporary);
            return Err(format!(
                "Bible translation order could not be saved: {error}"
            ));
        }
        self.list()
    }

    pub fn install(&self, path: &Path) -> Result<Translation, String> {
        let package = read_package(path)?;
        self.install_package(package)
    }

    pub fn install_public(
        &self,
        entry: &crate::public_bibles::Entry,
    ) -> Result<Translation, String> {
        if self.package_path(&entry.translation_id)?.exists() {
            return Err(format!(
                "Bible translation '{}' is already installed.",
                entry.translation_id
            ));
        }
        self.install_package(crate::public_bibles::download(entry)?)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        validate_translation_id(id)?;
        let path = self.package_path(id)?;
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("Bible translation is unavailable: {error}"))?;
        if !metadata.file_type().is_file() {
            return Err("Bible translation package must be a regular file.".into());
        }
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("Bible translation could not be resolved: {error}"))?;
        if !canonical.starts_with(&self.root) {
            return Err("Bible translation package escapes its package folder.".into());
        }
        fs::remove_file(canonical)
            .map_err(|error| format!("Bible translation could not be removed: {error}"))
    }

    pub fn books(&self, id: &str) -> Result<Vec<BookSummary>, String> {
        let package = self.load(id)?;
        Ok(package
            .books
            .iter()
            .map(|book| BookSummary {
                id: book.id.clone(),
                name: book.name.clone(),
                testament: match book_order(&book.id) {
                    Some(order) if order < OLD_TESTAMENT_BOOKS => Testament::Old,
                    Some(_) => Testament::New,
                    None => Testament::Other,
                },
                chapters: book
                    .chapters
                    .iter()
                    .map(|chapter| ChapterSummary {
                        number: chapter.number,
                        verses: chapter.verses.iter().map(|verse| verse.number).collect(),
                    })
                    .collect(),
            })
            .collect())
    }

    pub fn resolve_reference(
        &self,
        translation_id: &str,
        reference: &str,
    ) -> Result<PassageRequest, String> {
        let package = self.load(translation_id)?;
        let input = reference.trim();
        if input.is_empty() || input.len() > 300 {
            return Err("Bible reference must contain no more than 300 characters.".into());
        }
        let separator = input
            .rfind(char::is_whitespace)
            .ok_or("Bible reference must include a book and chapter.")?;
        let book_label = input[..separator].trim();
        let range = input[separator..].trim();
        let book = find_book(&package.books, book_label)
            .ok_or_else(|| format!("Book {book_label:?} is not available in this translation."))?;
        let (start_chapter, start_verse, end_chapter, end_verse) = parse_reference_range(range)?;
        if start_chapter == 0
            || start_chapter > 200
            || end_chapter == 0
            || end_chapter > 200
            || end_chapter < start_chapter
            || end_chapter - start_chapter > 10
            || start_verse.is_some_and(|verse| verse == 0 || verse > 200)
            || end_verse.is_some_and(|verse| verse == 0 || verse > 200)
            || (start_chapter == end_chapter
                && start_verse
                    .zip(end_verse)
                    .is_some_and(|(start, end)| end < start))
        {
            return Err("Bible reference range is invalid.".into());
        }
        Ok(PassageRequest {
            translation_ids: vec![translation_id.into()],
            book_id: book.id.clone(),
            chapter_start: start_chapter,
            chapter_end: end_chapter,
            verse_start: start_verse,
            verse_end: end_verse,
        })
    }

    pub fn passage(&self, request: &PassageRequest) -> Result<Passage, String> {
        validate_book_id(&request.book_id)?;
        if request.translation_ids.is_empty()
            || request.translation_ids.len() > MAX_PARALLEL_TRANSLATIONS
            || request
                .translation_ids
                .iter()
                .any(|id| validate_translation_id(id).is_err())
        {
            return Err(format!(
                "A passage requires 1 to {MAX_PARALLEL_TRANSLATIONS} valid translation IDs."
            ));
        }
        if request.chapter_start == 0
            || request.chapter_start > 200
            || request.chapter_end > 200
            || request.chapter_end < request.chapter_start
            || request.chapter_end - request.chapter_start > 10
            || request
                .verse_start
                .is_some_and(|verse| verse == 0 || verse > 200)
            || request
                .verse_end
                .is_some_and(|verse| verse == 0 || verse > 200)
            || (request.chapter_start == request.chapter_end
                && request
                    .verse_start
                    .zip(request.verse_end)
                    .is_some_and(|(start, end)| end < start))
        {
            return Err("Bible passage range is invalid.".into());
        }
        let unique_ids = request.translation_ids.iter().collect::<HashSet<_>>();
        if unique_ids.len() != request.translation_ids.len() {
            return Err("Bible passage contains a duplicate translation ID.".into());
        }

        let mut results = Vec::with_capacity(request.translation_ids.len());
        for id in &request.translation_ids {
            let package = self.load(id)?;
            results.push(passage_in_package(&package, request)?);
        }
        let expected = results[0]
            .verses
            .iter()
            .map(|verse| (verse.chapter, verse.verse))
            .collect::<Vec<_>>();
        if results.iter().skip(1).any(|result| {
            result
                .verses
                .iter()
                .map(|verse| (verse.chapter, verse.verse))
                .collect::<Vec<_>>()
                != expected
        }) {
            return Err(
                "Selected translations use different verse numbering for this passage.".into(),
            );
        }
        let first_verse = results[0]
            .verses
            .first()
            .ok_or("Bible passage contains no verses.")?;
        let last_verse = results[0]
            .verses
            .last()
            .ok_or("Bible passage contains no verses.")?;
        let book_name = first_verse.book_name.clone();
        let reference = format_reference(
            &book_name,
            first_verse.chapter,
            first_verse.verse,
            last_verse.chapter,
            last_verse.verse,
        );
        Ok(Passage {
            book_id: request.book_id.clone(),
            book_name,
            chapter_start: first_verse.chapter,
            chapter_end: last_verse.chapter,
            verse_start: first_verse.verse,
            verse_end: last_verse.verse,
            reference,
            translations: results,
        })
    }

    pub fn search(&self, request: &SearchRequest) -> Result<SearchResults, String> {
        validate_translation_id(&request.translation_id)?;
        if request.query.len() > 512 {
            return Err("Bible search query must be no longer than 512 bytes.".into());
        }
        let terms = request
            .query
            .split_whitespace()
            .map(search_text)
            .filter(|term| !term.is_empty())
            .collect::<Vec<_>>();
        if terms.is_empty() {
            return Err("Bible search query must not be empty.".into());
        }
        if terms.iter().any(|term| term.len() > 128) {
            return Err("Bible search terms must be no longer than 128 bytes.".into());
        }
        let package = self.load(&request.translation_id)?;
        let mut matches = Vec::new();
        for book in &package.books {
            for chapter in &book.chapters {
                for verse in &chapter.verses {
                    let text = search_text(&verse.text);
                    if terms.iter().all(|term| text.contains(term)) {
                        matches.push(Verse {
                            book_id: book.id.clone(),
                            book_name: book.name.clone(),
                            chapter: chapter.number,
                            verse: verse.number,
                            text: verse.text.clone(),
                        });
                    }
                }
            }
        }
        let total = u32::try_from(matches.len())
            .map_err(|_| "Bible search returned too many results.".to_string())?;
        let start = (request.offset as usize).min(matches.len());
        let end = start
            .saturating_add(SEARCH_LIMIT as usize)
            .min(matches.len());
        Ok(SearchResults {
            results: matches[start..end].to_vec(),
            total,
            offset: request.offset,
            limit: SEARCH_LIMIT,
        })
    }

    fn install_package(&self, package: BiblePackage) -> Result<Translation, String> {
        let package = validate_package(package)?;
        let id = &package.translation.id;
        let path = self.package_path(id)?;
        match fs::symlink_metadata(&path) {
            Ok(_) => return Err(format!("Bible translation '{id}' is already installed.")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "Bible translation path could not be inspected: {error}"
                ))
            }
        }
        let bytes = serde_json::to_vec(&package)
            .map_err(|error| format!("Bible translation could not be encoded: {error}"))?;
        if bytes.len() as u64 > MAX_PACKAGE_BYTES {
            return Err("Bible package exceeds the 20 MiB size limit.".into());
        }
        let temporary = self
            .root
            .join(format!(".{id}-{}.tmp", uuid::Uuid::new_v4()));
        let result: Result<(), String> = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|error| format!("Bible package could not be staged: {error}"))?;
            file.write_all(&bytes)
                .and_then(|_| file.sync_all())
                .map_err(|error| format!("Bible package could not be saved: {error}"))?;
            fs::hard_link(&temporary, &path)
                .map_err(|error| format!("Bible translation could not be installed: {error}"))?;
            fs::remove_file(&temporary).map_err(|error| {
                format!("Bible package staging file could not be removed: {error}")
            })?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result?;
        Ok(package.translation)
    }

    fn load(&self, id: &str) -> Result<BiblePackage, String> {
        validate_translation_id(id)?;
        let path = self.package_path(id)?;
        let package = read_package(&path)?;
        if package.translation.id != id {
            return Err("Bible package file name does not match its translation ID.".into());
        }
        Ok(package)
    }

    fn package_path(&self, id: &str) -> Result<PathBuf, String> {
        validate_translation_id(id)?;
        let path = self.root.join(format!("{id}.json"));
        if path.exists() {
            let canonical = path
                .canonicalize()
                .map_err(|error| format!("Bible package path could not be resolved: {error}"))?;
            if !canonical.starts_with(&self.root) {
                return Err("Bible package path escapes its package folder.".into());
            }
        }
        Ok(path)
    }
}

fn passage_in_package(
    package: &BiblePackage,
    request: &PassageRequest,
) -> Result<PassageTranslation, String> {
    let book = package
        .books
        .iter()
        .find(|book| book.id == request.book_id)
        .ok_or_else(|| {
            format!(
                "{} is not available in {}.",
                request.book_id, package.translation.abbreviation
            )
        })?;
    let mut verses = Vec::new();
    for chapter_number in request.chapter_start..=request.chapter_end {
        let chapter = book
            .chapters
            .iter()
            .find(|chapter| chapter.number == chapter_number)
            .ok_or_else(|| {
                format!(
                    "{} {} is unavailable in {}.",
                    book.name, chapter_number, package.translation.abbreviation
                )
            })?;
        let first_requested = if chapter_number == request.chapter_start {
            request.verse_start
        } else {
            None
        };
        let last_requested = if chapter_number == request.chapter_end {
            request.verse_end
        } else {
            None
        };
        let first_available = chapter
            .verses
            .first()
            .ok_or_else(|| {
                format!(
                    "{} {} contains no verses in {}.",
                    book.name, chapter_number, package.translation.abbreviation
                )
            })?
            .number;
        let last_available = chapter
            .verses
            .last()
            .ok_or_else(|| {
                format!(
                    "{} {} contains no verses in {}.",
                    book.name, chapter_number, package.translation.abbreviation
                )
            })?
            .number;
        let start = first_requested.unwrap_or(first_available);
        let end = last_requested.unwrap_or(last_available);
        if end < start {
            return Err("Bible passage verse range is invalid.".into());
        }
        let selected = chapter
            .verses
            .iter()
            .filter(|verse| (start..=end).contains(&verse.number))
            .collect::<Vec<_>>();
        if request.verse_start.is_some() || request.verse_end.is_some() {
            for number in start..=end {
                if !selected.iter().any(|verse| verse.number == number) {
                    return Err(format!(
                        "Requested verse {} {}:{} is unavailable in {}.",
                        book.name, chapter_number, number, package.translation.abbreviation
                    ));
                }
            }
        }
        for text in selected {
            verses.push(Verse {
                book_id: book.id.clone(),
                book_name: book.name.clone(),
                chapter: chapter_number,
                verse: text.number,
                text: text.text.clone(),
            });
        }
    }
    Ok(PassageTranslation {
        translation: package.translation.clone(),
        verses,
    })
}

fn read_package(path: &Path) -> Result<BiblePackage, String> {
    let file =
        File::open(path).map_err(|error| format!("Bible package could not be opened: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("Bible package could not be inspected: {error}"))?;
    if !metadata.is_file() {
        return Err("Bible package must be a regular file.".into());
    }
    if metadata.len() > MAX_PACKAGE_BYTES {
        return Err("Bible package exceeds the 20 MiB size limit.".into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_PACKAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Bible package could not be read: {error}"))?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err("Bible package exceeds the 20 MiB size limit.".into());
    }
    let package: BiblePackage = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Bible package JSON is invalid: {error}"))?;
    validate_package(package)
}

/// Text for comparison: lowercase, without accents, vowel marks and punctuation.
pub fn search_text(value: &str) -> String {
    let marks = icu_normalizer::properties::CanonicalCombiningClassMapBorrowed::new();
    let mut text = String::with_capacity(value.len());
    for character in icu_normalizer::DecomposingNormalizerBorrowed::new_nfd()
        .normalize_iter(value.chars().flat_map(char::to_lowercase))
    {
        // Letters that Unicode does not take apart.
        match character {
            'ß' => text.push_str("ss"),
            'æ' => text.push_str("ae"),
            'œ' => text.push_str("oe"),
            'ø' => text.push('o'),
            'ł' => text.push('l'),
            'đ' | 'ð' => text.push('d'),
            'ı' => text.push('i'),
            'ς' => text.push('σ'),
            '\u{671}' => text.push('\u{627}'),
            '\u{640}' => {}
            _ if character.is_whitespace() => text.push(character),
            _ if character.is_alphanumeric() && marks.get_u8(character) == 0 => {
                text.push(character)
            }
            _ => {}
        }
    }
    text
}

/// The book with this ID or name, or else the first book whose name starts with the label ("ps", "1 cor").
fn find_book<'a>(books: &'a [Book], label: &str) -> Option<&'a Book> {
    let compact = |value: &str| search_text(value).replace(char::is_whitespace, "");
    let label = compact(label);
    if label.is_empty() {
        return None;
    }
    books
        .iter()
        .find(|book| compact(&book.id) == label || compact(&book.name) == label)
        .or_else(|| {
            books
                .iter()
                .find(|book| compact(&book.name).starts_with(&label))
        })
}

fn parse_reference_range(value: &str) -> Result<(u32, Option<u32>, u32, Option<u32>), String> {
    let mut parts = value.split('-');
    let start = parse_reference_point(parts.next().unwrap_or_default())?;
    let end = match parts.next() {
        Some(value) => {
            if parts.next().is_some() {
                return Err("Bible reference may contain only one range separator.".into());
            }
            if value.contains(':') {
                parse_reference_point(value)?
            } else if start.1.is_some() {
                let verse = value
                    .parse::<u32>()
                    .map_err(|_| "Bible reference ending verse is invalid.")?;
                (start.0, Some(verse))
            } else {
                return Err("A chapter range must include a verse on each end.".into());
            }
        }
        None => match start.1 {
            Some(verse) => (start.0, Some(verse)),
            None => (start.0, None),
        },
    };
    Ok((start.0, start.1, end.0, end.1))
}

fn parse_reference_point(value: &str) -> Result<(u32, Option<u32>), String> {
    let mut parts = value.split(':');
    let chapter = parts
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or("Bible reference chapter is invalid.")?;
    let verse = match parts.next() {
        Some(value) => Some(
            value
                .parse::<u32>()
                .map_err(|_| "Bible reference verse is invalid.")?,
        ),
        None => None,
    };
    if parts.next().is_some() {
        return Err("Bible reference point is invalid.".into());
    }
    Ok((chapter, verse))
}

fn validate_package(mut package: BiblePackage) -> Result<BiblePackage, String> {
    if package.schema != PACKAGE_SCHEMA || package.version != PACKAGE_VERSION {
        return Err(format!(
            "Unsupported Bible package schema or version; expected {PACKAGE_SCHEMA} version {PACKAGE_VERSION}."
        ));
    }
    validate_translation(&package.translation)?;
    if package.books.is_empty() || package.books.len() > 200 {
        return Err("Bible package must contain 1 to 200 books.".into());
    }
    let mut book_ids = HashSet::new();
    let mut book_names = HashSet::new();
    let mut verse_count = 0_usize;
    for book in &mut package.books {
        validate_book_id(&book.id)?;
        if !book_ids.insert(book.id.clone()) {
            return Err(format!(
                "Bible package contains duplicate book {}.",
                book.id
            ));
        }
        validate_label(&book.name, "Bible book name", 200)?;
        if !book_names.insert(book.name.to_lowercase()) {
            return Err(format!(
                "Bible package contains duplicate book name {:?}.",
                book.name
            ));
        }
        if book.chapters.is_empty() || book.chapters.len() > 200 {
            return Err(format!(
                "Bible book {} has an invalid chapter list.",
                book.id
            ));
        }
        book.chapters.sort_by_key(|chapter| chapter.number);
        let mut chapter_numbers = HashSet::new();
        for chapter in &mut book.chapters {
            if chapter.number == 0
                || chapter.number > 200
                || !chapter_numbers.insert(chapter.number)
            {
                return Err(format!(
                    "Bible book {} has an invalid or duplicate chapter number.",
                    book.id
                ));
            }
            if chapter.verses.is_empty() {
                return Err(format!(
                    "Bible chapter {} {} contains no verses.",
                    book.id, chapter.number
                ));
            }
            chapter.verses.sort_by_key(|verse| verse.number);
            let mut verse_numbers = HashSet::new();
            for verse in &chapter.verses {
                if verse.number == 0 || verse.number > 200 || !verse_numbers.insert(verse.number) {
                    return Err(format!(
                        "Bible chapter {} {} has an invalid or duplicate verse number.",
                        book.id, chapter.number
                    ));
                }
                validate_label(&verse.text, "Bible verse text", 20_000)?;
                verse_count += 1;
            }
        }
    }
    if verse_count > 100_000 {
        return Err("Bible package contains too many verses.".into());
    }
    package.books.sort_by(|left, right| {
        book_order(&left.id)
            .unwrap_or(usize::MAX)
            .cmp(&book_order(&right.id).unwrap_or(usize::MAX))
            .then(left.id.cmp(&right.id))
    });
    Ok(package)
}

fn validate_translation(translation: &Translation) -> Result<(), String> {
    validate_translation_id(&translation.id)?;
    validate_label(&translation.name, "Bible translation name", 200)?;
    validate_label(
        &translation.abbreviation,
        "Bible translation abbreviation",
        32,
    )?;
    validate_label(&translation.language, "Bible translation language", 35)?;
    validate_https_url(&translation.source_url, "Bible source URL")?;
    validate_label(&translation.license.name, "Bible license name", 100)?;
    validate_https_url(&translation.license.url, "Bible license URL")?;
    if let Some(notice) = &translation.license.notice {
        validate_label(notice, "Bible license notice", 512)?;
    }
    Ok(())
}

fn validate_label(value: &str, label: &str, max_bytes: usize) -> Result<(), String> {
    if value.trim().is_empty()
        || value.len() > max_bytes
        || value.chars().any(|character| character == '\0')
    {
        return Err(format!("{label} is invalid."));
    }
    Ok(())
}

fn validate_https_url(value: &str, label: &str) -> Result<(), String> {
    let parsed = url::Url::parse(value).map_err(|_| format!("{label} is invalid."))?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(format!("{label} must be an HTTPS URL without credentials."));
    }
    Ok(())
}

fn validate_translation_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || id.starts_with('-')
        || id.ends_with('-')
    {
        return Err(
            "Bible translation ID must use lowercase letters, digits, and interior hyphens.".into(),
        );
    }
    Ok(())
}

fn validate_book_id(id: &str) -> Result<(), String> {
    // Validate the stable code shape rather than a Protestant-canon allowlist.
    let bytes = id.as_bytes();
    if bytes.len() != 3
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        || !bytes.iter().any(u8::is_ascii_uppercase)
    {
        return Err(format!(
            "Bible book ID {id:?} must be a three-character USFM-style code (uppercase letters and digits)."
        ));
    }
    Ok(())
}

pub(crate) fn book_order(id: &str) -> Option<usize> {
    CANONICAL_BOOKS.iter().position(|book| *book == id)
}

pub(crate) fn format_reference(
    book_name: &str,
    chapter_start: u32,
    verse_start: u32,
    chapter_end: u32,
    verse_end: u32,
) -> String {
    if chapter_start == chapter_end && verse_start == verse_end {
        format!("{book_name} {chapter_start}:{verse_start}")
    } else if chapter_start == chapter_end {
        format!("{book_name} {chapter_start}:{verse_start}-{verse_end}")
    } else {
        format!("{book_name} {chapter_start}:{verse_start}-{chapter_end}:{verse_end}")
    }
}

const OLD_TESTAMENT_BOOKS: usize = 39;

const CANONICAL_BOOKS: [&str; 66] = [
    "GEN", "EXO", "LEV", "NUM", "DEU", "JOS", "JDG", "RUT", "1SA", "2SA", "1KI", "2KI", "1CH",
    "2CH", "EZR", "NEH", "EST", "JOB", "PSA", "PRO", "ECC", "SNG", "ISA", "JER", "LAM", "EZK",
    "DAN", "HOS", "JOL", "AMO", "OBA", "JON", "MIC", "NAM", "HAB", "ZEP", "HAG", "ZEC", "MAL",
    "MAT", "MRK", "LUK", "JHN", "ACT", "ROM", "1CO", "2CO", "GAL", "EPH", "PHP", "COL", "1TH",
    "2TH", "1TI", "2TI", "TIT", "PHM", "HEB", "JAS", "1PE", "2PE", "1JN", "2JN", "3JN", "JUD",
    "REV",
];

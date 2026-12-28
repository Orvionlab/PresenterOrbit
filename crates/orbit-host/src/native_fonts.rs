//! The fonts every native text renderer uses: the system fonts, the fonts Office downloaded, and
//! the fonts imported from presentations into the application data folder.

use cosmic_text::{
    fontdb::{Database, FaceInfo, Language, Source, Stretch, Style, Weight},
    skrifa::{string::StringId, FontRef, MetadataProvider},
    FontSystem,
};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::SystemTime,
};

/// File name suffix, bold and italic of the four faces a presentation can embed.
pub(crate) const FACES: [(&str, bool, bool); 4] = [
    ("regular", false, false),
    ("bold", true, false),
    ("italic", false, true),
    ("boldItalic", true, true),
];

struct Fonts {
    directory: Option<PathBuf>,
    modified: Option<SystemTime>,
    system: Option<(String, Database)>,
    current: Option<Database>,
}

static FONTS: Mutex<Fonts> = Mutex::new(Fonts {
    directory: None,
    modified: None,
    system: None,
    current: None,
});
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn fonts() -> MutexGuard<'static, Fonts> {
    FONTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes when imported fonts were added, so a renderer knows its font system is out of date.
pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Sets the folder with imported fonts. The UI and output process of one installation share it.
pub fn use_directory(directory: PathBuf) {
    let mut fonts = fonts();
    fonts.modified = modified(&directory);
    fonts.directory = Some(directory);
    fonts.current = None;
    GENERATION.fetch_add(1, Ordering::Release);
}

/// Picks up fonts that this or the other process imported since the last call.
pub(crate) fn refresh() {
    let mut fonts = fonts();
    let modified = fonts.directory.as_deref().and_then(modified);
    if modified != fonts.modified {
        fonts.modified = modified;
        fonts.current = None;
        GENERATION.fetch_add(1, Ordering::Release);
    }
}

fn modified(directory: &Path) -> Option<SystemTime> {
    fs::metadata(directory).ok()?.modified().ok()
}

fn with_database<T>(read: impl FnOnce(&str, &Database) -> T) -> T {
    let mut fonts = fonts();
    let Fonts {
        directory,
        system,
        current,
        ..
    } = &mut *fonts;
    let (locale, system) = system.get_or_insert_with(system_fonts);
    let database = current.get_or_insert_with(|| {
        let mut database = system.clone();
        if let Some(directory) = directory {
            load_imported(&mut database, directory);
        }
        database
    });
    read(locale, database)
}

pub(crate) fn font_system() -> FontSystem {
    with_database(|locale, database| {
        FontSystem::new_with_locale_and_db(locale.to_string(), database.clone())
    })
}

pub fn installed_font_families() -> Vec<String> {
    with_database(|_, database| {
        normalize_families(
            database
                .faces()
                .flat_map(|face| face.families.iter().map(|(name, _)| name.clone())),
        )
    })
}

fn system_fonts() -> (String, Database) {
    let (locale, mut database) = FontSystem::new().into_locale_and_db();
    #[cfg(windows)]
    if let Some(local) = dirs::data_local_dir() {
        database.load_fonts_dir(local.join("Microsoft/FontCache/4/CloudFonts"));
    }
    add_style_families(&mut database);
    (locale, database)
}

/// fontdb files "Calibri Light" under "Calibri" only, while Office stores the full family name.
fn add_style_families(database: &mut Database) {
    let known = database
        .faces()
        .flat_map(|face| face.families.iter().map(|(name, _)| name.to_lowercase()))
        .collect::<HashSet<_>>();
    let mut families = BTreeMap::<String, Vec<(FaceInfo, bool, bool)>>::new();
    for face in database.faces() {
        let names = database.with_face_data(face.id, |data, index| {
            let font = FontRef::from_index(data, index).ok()?;
            let name = |id| {
                font.localized_strings(id)
                    .english_or_first()
                    .map(|name| name.chars().collect::<String>())
            };
            Some((
                name(StringId::FAMILY_NAME)?,
                name(StringId::SUBFAMILY_NAME)?,
            ))
        });
        if let Some((family, style)) = names.flatten() {
            if !known.contains(&family.to_lowercase()) {
                families.entry(family).or_default().push((
                    face.clone(),
                    style.contains("Bold"),
                    face.style != Style::Normal,
                ));
            }
        }
    }
    for (family, faces) in families {
        add_family(database, &family, &faces);
    }
}

/// Adds all four styles of a family. The layout engine takes another font when a style is absent,
/// so an absent style uses the nearest face of the family.
fn add_family(database: &mut Database, family: &str, faces: &[(FaceInfo, bool, bool)]) {
    for (_, bold, italic) in FACES {
        let nearest = faces
            .iter()
            .min_by_key(|(_, b, i)| (*i != italic, *b != bold));
        if let Some((face, ..)) = nearest {
            let mut face = face.clone();
            face.families = vec![(family.to_string(), Language::English_UnitedStates)];
            face.weight = if bold { Weight::BOLD } else { Weight::NORMAL };
            face.style = if italic { Style::Italic } else { Style::Normal };
            face.stretch = Stretch::Normal;
            database.push_face_info(face);
        }
    }
}

fn load_imported(database: &mut Database, directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut families = BTreeMap::<String, Vec<(FaceInfo, bool, bool)>>::new();
    for path in entries.flatten().map(|entry| entry.path()) {
        let Some((family, bold, italic)) = parse_file_name(&path) else {
            continue;
        };
        match fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(parse_face)
        {
            Ok(face) => families
                .entry(family)
                .or_default()
                .push((face, bold, italic)),
            Err(error) => eprintln!("[fonts] {} is unusable: {error}", path.display()),
        }
    }
    for (family, faces) in families {
        add_family(database, &family, &faces);
    }
}

fn parse_face(bytes: Vec<u8>) -> Result<FaceInfo, String> {
    let mut database = Database::new();
    database.load_font_source(Source::Binary(Arc::new(bytes)));
    let face = database.faces().next().cloned();
    face.ok_or_else(|| "the font data is invalid".into())
}

fn file_name(family: &str, style: &str) -> String {
    let family = url::form_urlencoded::byte_serialize(family.as_bytes())
        .collect::<String>()
        .replace('*', "%2A");
    format!("{family}.{style}.ttf")
}

fn parse_file_name(path: &Path) -> Option<(String, bool, bool)> {
    let (family, style) = path
        .file_name()?
        .to_str()?
        .strip_suffix(".ttf")?
        .rsplit_once('.')?;
    let (_, bold, italic) = FACES.into_iter().find(|(name, ..)| *name == style)?;
    let (family, _) = url::form_urlencoded::parse(family.as_bytes()).next()?;
    Some((family.into_owned(), bold, italic))
}

/// Stores the faces of a family, by their name in `FACES`, for this installation.
pub(crate) fn install(family: &str, faces: &[(&str, Vec<u8>)]) -> Result<(), String> {
    let directory = fonts()
        .directory
        .clone()
        .ok_or("the font folder is unavailable")?;
    for (_, bytes) in faces {
        parse_face(bytes.clone())?;
    }
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    for (style, bytes) in faces {
        let target = directory.join(file_name(family, style));
        if !target.exists() {
            let temporary = directory.join(format!("{}.tmp", uuid::Uuid::new_v4()));
            fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
            crate::workspace_sync::replace_file_atomically(&temporary, &target)?;
        }
    }
    refresh();
    Ok(())
}

fn normalize_families(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut names: Vec<String> = names
        .into_iter()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    names.sort_by(|left, right| {
        left.to_lowercase()
            .cmp(&right.to_lowercase())
            .then(left.cmp(right))
    });
    names.dedup_by(|left, right| left.to_lowercase() == right.to_lowercase());
    names
}

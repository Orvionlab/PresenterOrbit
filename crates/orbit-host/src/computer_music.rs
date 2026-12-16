//! Desktop media sessions, independent of Orbit's program audio.
#[derive(Clone, Copy)]
pub enum Action {
    Previous,
    Toggle,
    Next,
    Seek(f64),
}

impl Action {
    fn validate(self) -> Result<Self, Error> {
        if matches!(self, Self::Seek(seconds) if !seconds.is_finite() || seconds < 0.) {
            return Err(Error::Rejected);
        }
        Ok(self)
    }
}

#[derive(Debug)]
pub enum Error {
    Unavailable,
    PlayerctlMissing,
    Rejected,
}

pub struct Track {
    pub source: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub timeline: Option<(f64, f64)>,
    pub previous: bool,
    pub toggle: bool,
    pub next: bool,
    pub seekable: bool,
    pub artwork: Option<Artwork>,
}

pub enum Artwork {
    #[cfg(windows)]
    Bytes(Vec<u8>),
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Url(String),
    #[cfg(target_os = "macos")]
    Music,
}

impl Artwork {
    pub fn thumbnail(self) -> Option<Vec<u8>> {
        let bytes = match self {
            #[cfg(windows)]
            Self::Bytes(bytes) => bytes,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Self::Url(url) => desktop::read_cover(&url)?,
            #[cfg(target_os = "macos")]
            Self::Music => desktop::music_cover()?,
        };
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(80 * 1024 * 1024);
        reader.limits(limits);
        let mut output = std::io::Cursor::new(Vec::new());
        reader
            .decode()
            .ok()?
            .thumbnail(128, 128)
            .write_to(&mut output, image::ImageFormat::Png)
            .ok()?;
        Some(output.into_inner())
    }
}

#[cfg(windows)]
mod windows_player;
#[cfg(windows)]
pub use windows_player::session;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod desktop;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use desktop::session;

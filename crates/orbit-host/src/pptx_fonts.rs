//! Fonts embedded in a `.pptx` deck: Embedded OpenType parts, usually compressed.

use super::pptx_package::{child, children, parse, Package, Report, REL_NS};
use crate::native_fonts;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const SUBSET: u32 = 0x1;
const COMPRESSED: u32 = 0x4;
const XOR_ENCRYPTED: u32 = 0x1000_0000;

/// Installs the embedded fonts this computer lacks. Returns the family to use per lowercase
/// typeface of the deck.
pub fn install(
    package: &mut Package,
    part: &str,
    report: &mut Report,
) -> Result<HashMap<String, String>, String> {
    let text = package.text(part)?;
    let relationships = package.relationships(part)?;
    let document = parse(&text)?;
    let installed = native_fonts::installed_font_families();
    let mut families = HashMap::new();
    let Some(list) = child(document.root_element(), "embeddedFontLst") else {
        return Ok(families);
    };
    for font in children(list, "embeddedFont") {
        let Some(typeface) = child(font, "font").and_then(|font| font.attribute("typeface")) else {
            continue;
        };
        if installed
            .iter()
            .any(|family| family.eq_ignore_ascii_case(typeface))
        {
            continue;
        }
        let mut subset = false;
        let mut faces = Vec::new();
        let mut hash = Sha256::new();
        for (style, ..) in native_fonts::FACES {
            let Some(relationship) = child(font, style)
                .and_then(|face| face.attribute((REL_NS, "id")))
                .and_then(|id| relationships.get(id))
            else {
                continue;
            };
            let decoded = package.bytes(&relationship.target).and_then(|embedded| {
                hash.update(&embedded);
                decode(&embedded)
            });
            match decoded {
                Ok((bytes, partial)) => {
                    subset |= partial;
                    faces.push((style, bytes));
                }
                Err(error) => report.push(format!(
                    "embedded font {typeface} ({style}) could not be read: {error}"
                )),
            }
        }
        if faces.is_empty() {
            continue;
        }
        // A subset holds only the characters of its own deck, so other decks must not share it.
        let family = if subset {
            format!("{typeface} ({})", &format!("{:x}", hash.finalize())[..8])
        } else {
            typeface.to_string()
        };
        match native_fonts::install(&family, &faces) {
            Ok(()) => {
                families.insert(typeface.to_lowercase(), family);
            }
            Err(error) => report.push(format!(
                "embedded font {typeface} could not be stored: {error}"
            )),
        }
    }
    Ok(families)
}

/// The TrueType data of an Embedded OpenType font and whether it is a subset.
fn decode(eot: &[u8]) -> Result<(Vec<u8>, bool), String> {
    let field = |at: usize| {
        eot.get(at..at + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or("its header is incomplete")
    };
    let (size, flags) = (field(4)? as usize, field(12)?);
    let (license, magic) = (field(32)? & 0xffff, field(32)? >> 16);
    if magic != 0x504c {
        return Err("it is not an Embedded OpenType font".into());
    }
    // Restricted and preview-only fonts may not be used in an editable document.
    if license & 0xf != 0 && license & 0x8 == 0 {
        return Err("its license does not allow use in an editable presentation".into());
    }
    let subset = flags & SUBSET != 0;
    if flags & COMPRESSED != 0 {
        return Ok((decompress(eot)?, subset));
    }
    let start = eot
        .len()
        .checked_sub(size)
        .ok_or("its font data is incomplete")?;
    let mut bytes = eot[start..].to_vec();
    if flags & XOR_ENCRYPTED != 0 {
        bytes.iter_mut().for_each(|byte| *byte ^= 0x50);
    }
    Ok((bytes, subset))
}

// shortcut: only Windows can decompress MicroType Express, add a decoder when other platforms need it
#[cfg(not(windows))]
fn decompress(_: &[u8]) -> Result<Vec<u8>, String> {
    Err("compressed embedded fonts can only be read on Windows".into())
}

/// Loads the font privately through Windows and reads the decompressed TrueType data back.
#[cfg(windows)]
fn decompress(eot: &[u8]) -> Result<Vec<u8>, String> {
    use std::ffi::c_void;
    use windows::{
        core::{HSTRING, PCSTR},
        Win32::{Foundation::HANDLE, Graphics::Gdi::*},
    };

    unsafe extern "system" fn read(stream: *mut c_void, buffer: *mut c_void, length: u32) -> u32 {
        // SAFETY: `stream` is the slice passed below and `buffer` holds `length` bytes.
        unsafe {
            let stream = &mut *stream.cast::<&[u8]>();
            let count = stream.len().min(length as usize);
            std::ptr::copy_nonoverlapping(stream.as_ptr(), buffer.cast::<u8>(), count);
            *stream = &stream[count..];
            count as u32
        }
    }

    // GDI limits a face name to 31 characters. A unique one cannot match another font.
    let name = format!("Orbit{}", &uuid::Uuid::new_v4().simple().to_string()[..24]);
    let face = HSTRING::from(&name);
    let mut stream = eot;
    let mut handle = HANDLE::default();
    let mut status = 0;
    // SAFETY: every pointer outlives its call and each GDI object is released once.
    unsafe {
        let result = TTLoadEmbeddedFont(
            &mut handle,
            TTLOAD_PRIVATE,
            &mut EMBEDDED_FONT_PRIV_STATUS::default(),
            LICENSE_EDITABLE,
            &mut TTLOAD_EMBEDDED_FONT_STATUS::default(),
            Some(read),
            (&raw mut stream).cast(),
            &face,
            PCSTR::null(),
            None,
        );
        if result != 0 {
            return Err(format!("Windows could not load it (error {result:#x})"));
        }
        let context = CreateCompatibleDC(None);
        let font = CreateFontW(
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            0,
            &face,
        );
        let previous = SelectObject(context, font.into());
        let mut selected = [0; 32];
        let length = GetTextFaceW(context, Some(&mut selected)) as usize;
        let matches =
            String::from_utf16_lossy(&selected[..length.min(32)]).trim_end_matches('\0') == name;
        let size = GetFontData(context, 0, 0, None, 0);
        let mut bytes = Vec::new();
        if matches && size != GDI_ERROR as u32 {
            bytes.resize(size as usize, 0);
            if GetFontData(context, 0, 0, Some(bytes.as_mut_ptr().cast()), size) != size {
                bytes.clear();
            }
        }
        SelectObject(context, previous);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(context);
        TTDeleteEmbeddedFont(handle, 0, &mut status);
        if bytes.is_empty() {
            return Err("Windows returned no font data".into());
        }
        Ok(bytes)
    }
}

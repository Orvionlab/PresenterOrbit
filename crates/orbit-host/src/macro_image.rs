use image::DynamicImage;
use serde_json::{json, Value};
use std::{io::Cursor, path::Path};

pub fn choose(workspace_path: &Path) -> Result<Option<Value>, String> {
    crate::workspace::read_workspace(workspace_path)?;
    let Some(path) = rfd::FileDialog::new()
        .set_title("Choose icon image")
        .add_filter("Image", &["png", "jpg", "jpeg"])
        .pick_file()
    else {
        return Ok(None);
    };
    let metadata =
        std::fs::metadata(&path).map_err(|error| format!("Macro image is unavailable: {error}"))?;
    if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
        return Err("Macro image must be a file smaller than 4 MiB.".into());
    }
    let bytes =
        std::fs::read(path).map_err(|error| format!("Macro image could not be read: {error}"))?;
    Ok(Some(validate(&bytes)?))
}

pub fn validate(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("Macro image exceeds 4 MiB.".into());
    }
    let format =
        image::guess_format(bytes).map_err(|error| format!("Macro image is corrupt: {error}"))?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return Err("Macro images must be PNG or JPEG.".into());
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|error| format!("Macro image is corrupt or exceeds image bounds: {error}"))?;
    Ok(json!({"imageData": encode(bytes), "imageType": "ImageTypeCustom"}))
}

pub fn validate_data(data: &str) -> Result<(), String> {
    validate(&decode_data(data)?).map(|_| ())
}

/// Decode canonical base64 image data without validating the image format.
pub fn decode_data(data: &str) -> Result<Vec<u8>, String> {
    if data.len() > 5_592_408 || !data.len().is_multiple_of(4) {
        return Err("Macro image base64 is invalid or exceeds 4 MiB.".into());
    }
    let mut decoded = Vec::with_capacity(data.len() / 4 * 3);
    for chunk in data.as_bytes().as_chunks::<4>().0 {
        let mut value = 0u32;
        let mut padding = 0;
        for byte in chunk {
            let digit = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => {
                    padding += 1;
                    0
                }
                _ => return Err("Macro image base64 contains invalid bytes.".into()),
            };
            value = (value << 6) | u32::from(digit);
        }
        decoded.push((value >> 16) as u8);
        if padding < 2 {
            decoded.push((value >> 8) as u8);
        }
        if padding == 0 {
            decoded.push(value as u8);
        }
    }
    if encode(&decoded) != data {
        return Err("Macro image base64 is not canonical.".into());
    }
    Ok(decoded)
}

fn encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::new();
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = *chunk.get(1).unwrap_or(&0);
        let third = *chunk.get(2).unwrap_or(&0);
        output.push(TABLE[(first >> 2) as usize] as char);
        output.push(TABLE[(((first & 3) << 4) | (second >> 4)) as usize] as char);
        output.push(if chunk.len() > 1 {
            TABLE[(((second & 15) << 2) | (third >> 6)) as usize] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            TABLE[(third & 63) as usize] as char
        } else {
            '='
        });
    }
    output
}

pub(crate) fn custom_image(item: &Value) -> Result<DynamicImage, String> {
    let source = item["imageData"]
        .as_str()
        .ok_or("Custom icon data is unavailable.")?;
    let bytes = decode_data(source)?;
    validate(&bytes)?;
    image::load_from_memory(&bytes)
        .map_err(|error| format!("Custom icon image is invalid: {error}"))
}

pub fn render_custom_clear_group_icon(data: &str, color: [u8; 4]) -> Result<Vec<u8>, String> {
    const EDGE: u32 = 128;
    let glyph = custom_image(&json!({"imageData": data}))?
        .thumbnail(78, 78)
        .to_rgba8();
    let left = (EDGE - glyph.width()) / 2;
    let top = (EDGE - glyph.height()) / 2;
    // Transparent artwork cuts by alpha. Photos with opaque backgrounds cut by luminance.
    let opaque = glyph.pixels().all(|pixel| pixel[3] == 255);
    let badge = image::RgbaImage::from_fn(EDGE, EDGE, |x, y| {
        let centered = |position: u32| position as f32 + 0.5 - EDGE as f32 / 2.;
        let rim = (EDGE as f32 / 2. - centered(x).hypot(centered(y))).clamp(0., 1.);
        let cut = x
            .checked_sub(left)
            .zip(y.checked_sub(top))
            .and_then(|(x, y)| glyph.get_pixel_checked(x, y))
            .map_or(0., |pixel| {
                if opaque {
                    255. - (0.2126 * f32::from(pixel[0])
                        + 0.7152 * f32::from(pixel[1])
                        + 0.0722 * f32::from(pixel[2]))
                } else {
                    f32::from(pixel[3])
                }
            });
        let mut output = color;
        output[3] = (f32::from(color[3]) * rim * (1. - cut / 255.)).round() as u8;
        image::Rgba(output)
    });
    let mut bytes = Cursor::new(Vec::new());
    badge
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|error| format!("PNG icon encoding failed: {error}"))?;
    Ok(bytes.into_inner())
}

pub(crate) fn apply_tint(image: &mut DynamicImage, color: &str) -> Result<(), String> {
    let [red, green, blue, alpha] = color_components(color)?;
    let mut rgba = image.to_rgba8();
    for pixel in rgba.pixels_mut() {
        pixel[0] = red;
        pixel[1] = green;
        pixel[2] = blue;
        pixel[3] = ((u16::from(pixel[3]) * u16::from(alpha)) / 255) as u8;
    }
    *image = DynamicImage::ImageRgba8(rgba);
    Ok(())
}

pub(crate) fn color_components(color: &str) -> Result<[u8; 4], String> {
    let hex = color
        .strip_prefix('#')
        .ok_or("Icon color must be a hexadecimal color.")?;
    if !matches!(hex.len(), 6 | 8) || !hex.chars().all(|value| value.is_ascii_hexdigit()) {
        return Err("Icon color must be a hexadecimal color.".into());
    }
    let component = |index| {
        u8::from_str_radix(&hex[index..index + 2], 16)
            .map_err(|_| "Icon color is invalid.".to_string())
    };
    Ok([
        component(0)?,
        component(2)?,
        component(4)?,
        if hex.len() == 8 { component(6)? } else { 255 },
    ])
}

//! Windows metafiles (EMF and WMF) as pictures, drawn by Windows itself.
use image::RgbaImage;

#[cfg(not(windows))]
pub(super) fn render(_: &[u8]) -> Result<RgbaImage, String> {
    Err("EMF and WMF pictures can only be imported on Windows".into())
}

#[cfg(windows)]
pub(super) fn render(bytes: &[u8]) -> Result<RgbaImage, String> {
    use windows::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteEnhMetaFile, DeleteObject,
            GdiFlush, GetEnhMetaFileHeader, PlayEnhMetaFile, SelectObject, SetEnhMetaFileBits,
            BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, ENHMETAHEADER, HGDIOBJ,
        },
        System::DataExchange::{SetWinMetaFileBits, METAFILEPICT},
    };
    const LONGEST: f64 = 2048.0;
    const PLACEABLE: [u8; 4] = [0xD7, 0xCD, 0xC6, 0x9A];
    // SAFETY: every handle is checked before use and released once, and the pixels are read
    // while their bitmap exists, within the size it was made with.
    unsafe {
        let metafile = if bytes.starts_with(&PLACEABLE) {
            let word = |at: usize| {
                bytes
                    .get(at..at + 2)
                    .map(|pair| i32::from(i16::from_le_bytes([pair[0], pair[1]])))
                    .ok_or("the metafile is incomplete")
            };
            let inch = word(14)?.max(1);
            // The size in hundredths of a millimetre, with free proportions.
            let extent = |low: i32, high: i32| (high - low).abs() * 2540 / inch;
            let picture = METAFILEPICT {
                mm: 8,
                xExt: extent(word(6)?, word(10)?),
                yExt: extent(word(8)?, word(12)?),
                ..Default::default()
            };
            let records = bytes.get(22..).ok_or("the metafile is incomplete")?;
            SetWinMetaFileBits(records, None, Some(&picture))
        } else if bytes.get(40..44) == Some(b" EMF") {
            SetEnhMetaFileBits(bytes)
        } else {
            SetWinMetaFileBits(bytes, None, None)
        };
        if metafile.is_invalid() {
            return Err("the metafile cannot be read".into());
        }
        let mut header = ENHMETAHEADER::default();
        let size = std::mem::size_of::<ENHMETAHEADER>() as u32;
        let read = GetEnhMetaFileHeader(metafile, size, Some(&mut header));
        let frame = header.rclFrame;
        let (w, h) = (
            f64::from(frame.right) - f64::from(frame.left),
            f64::from(frame.bottom) - f64::from(frame.top),
        );
        if read == 0 || w <= 0.0 || h <= 0.0 {
            let _ = DeleteEnhMetaFile(Some(metafile));
            return Err("the metafile has no size".into());
        }
        let scale = LONGEST / w.max(h);
        let (width, height) = (
            (w * scale).round().max(1.0) as i32,
            (h * scale).round().max(1.0) as i32,
        );
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // GDI writes no transparency. What differs between white and black paper is transparent.
        let draw = |paper: u8| -> Result<Vec<u8>, String> {
            let context = CreateCompatibleDC(None);
            let mut pixels = std::ptr::null_mut();
            let bitmap =
                CreateDIBSection(Some(context), &info, DIB_RGB_COLORS, &mut pixels, None, 0);
            let Ok(bitmap) = bitmap else {
                let _ = DeleteDC(context);
                return Err("there is no memory for the metafile".into());
            };
            let length = width as usize * height as usize * 4;
            let data = std::slice::from_raw_parts_mut(pixels.cast::<u8>(), length);
            data.fill(paper);
            let previous = SelectObject(context, HGDIOBJ(bitmap.0));
            let area = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            let played = PlayEnhMetaFile(context, metafile, &area).as_bool();
            let _ = GdiFlush();
            let copy = data.to_vec();
            SelectObject(context, previous);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(context);
            // Playing reports an unknown record as a failure, although it draws the others.
            if !played
                && copy
                    .iter()
                    .enumerate()
                    .all(|(i, v)| i % 4 == 3 || *v == paper)
            {
                return Err("the metafile cannot be drawn".into());
            }
            Ok(copy)
        };
        let drawn = draw(255).and_then(|white| Ok((white, draw(0)?)));
        let _ = DeleteEnhMetaFile(Some(metafile));
        let (white, black) = drawn?;
        let mut image = RgbaImage::new(width as u32, height as u32);
        for (pixel, (white, black)) in image.pixels_mut().zip(
            white
                .as_chunks::<4>()
                .0
                .iter()
                .zip(black.as_chunks::<4>().0),
        ) {
            let through = (0..3)
                .map(|channel| i32::from(white[channel]) - i32::from(black[channel]))
                .max()
                .unwrap_or(0)
                .clamp(0, 255);
            let alpha = 255 - through;
            let color = |channel: usize| {
                (i32::from(black[channel]) * 255 / alpha.max(1)).clamp(0, 255) as u8
            };
            pixel.0 = [color(2), color(1), color(0), alpha as u8];
        }
        Ok(image)
    }
}

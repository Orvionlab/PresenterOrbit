use super::{Layer, Look};
use crate::native_render::NativeRenderRuntime;
use image::{imageops, DynamicImage, GrayImage, Luma, RgbaImage};

/// Rows in a word picture that repeats sideways without a seam. The shader reads one row at a time.
const ROWS: u32 = 8;
/// The tallest a line may be in a picture with separate lines, as a part of its height.
const TALLEST: f32 = 0.22;

pub(super) struct Words {
    pub image: DynamicImage,
    pub rows: f32,
    /// How often a phrase repeats in the picture, or its number of lines.
    pub count: f32,
}

fn draw(renderer: &mut NativeRenderRuntime, text: &str, height: u32) -> Option<GrayImage> {
    let size = height as f32 * 0.72;
    let width = ((text.chars().count() as f32 + 2.) * size * 1.3).ceil() as u32;
    let tall = height * 2;
    let mut pixels = vec![0; (width * tall * 4) as usize];
    let mut style = serde_json::Map::new();
    style.insert("fontWeight".into(), 700.into());
    style.insert("textVerticalAlign".into(), "middle".into());
    style.insert("textHorizontalAlign".into(), "center".into());
    renderer.draw_text_box(
        &mut pixels,
        width as usize,
        tall as usize,
        text,
        0,
        0,
        width as usize,
        tall as usize,
        size,
        [255; 4],
        &style,
    );
    let ink = GrayImage::from_fn(width, tall, |x, y| {
        Luma([pixels[((y * width + x) * 4 + 3) as usize]])
    });
    let mut columns = (0..width).filter(|x| (0..tall).any(|y| ink.get_pixel(*x, y)[0] > 8));
    let left = columns.next()?;
    let right = columns.next_back().unwrap_or(left);
    // Every word keeps the same height, so that letters with tails stay on one line with the rest.
    Some(imageops::crop_imm(&ink, left, (tall - height) / 2, right - left + 1, height).to_image())
}

fn place(canvas: &mut GrayImage, word: &GrayImage, left: f32, top: i64) {
    imageops::overlay(canvas, word, left.round() as i64, top);
}

/// Spreads whole copies of `word` over `width`; returns how many fit.
fn repeat(canvas: &mut GrayImage, word: &GrayImage, gap: u32, top: i64) -> u32 {
    let width = canvas.width();
    let copies = (width / (word.width() + gap)).max(1);
    let word = if word.width() + gap > width {
        let fitted = width.saturating_sub(gap).max(1);
        imageops::resize(word, fitted, word.height(), imageops::FilterType::Triangle)
    } else {
        word.clone()
    };
    for i in 0..copies {
        place(
            canvas,
            &word,
            i as f32 * width as f32 / copies as f32 + gap as f32 / 2.,
            top,
        );
    }
    copies
}

impl Words {
    pub fn new(layer: &Layer, (width, height): (u32, u32)) -> Option<Self> {
        let look = layer.look.filter(|look| look.is_words())?;
        let lines: Vec<&str> = layer
            .text
            .as_deref()
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            return None;
        }
        let mut renderer = NativeRenderRuntime::new_static_preview();
        let mut rows = ROWS;
        let mut row = (height / rows).max(1);
        let gap = row / 3;
        let phrase = lines.join("  ");
        let mut picture = GrayImage::new(width, height);
        let count = match look {
            Look::WordWall | Look::WordRain => {
                picture = GrayImage::new(width, row * rows);
                for i in 0..ROWS {
                    let line = lines[i as usize % lines.len()];
                    if let Some(word) = draw(&mut renderer, line, row) {
                        repeat(&mut picture, &word, gap, i64::from(i * row));
                    }
                }
                ROWS
            }
            Look::WordRing | Look::WordVortex => {
                let word = draw(&mut renderer, &phrase, row)?;
                rows = 1;
                picture = GrayImage::new((word.width() + gap).min(width), row);
                repeat(&mut picture, &word, gap, 0);
                1
            }
            Look::Marquee => {
                // One long line, cut into as few rows as it takes to keep the letters sharp.
                rows = 2;
                row = height / rows;
                let mut word = draw(&mut renderer, &phrase, row)?;
                while word.width() + row > width * rows && rows < 16 {
                    rows *= 2;
                    row = (height / rows).max(1);
                    word = draw(&mut renderer, &phrase, row)?;
                }
                let mut long = GrayImage::new(width * rows, row);
                let copies = repeat(&mut long, &word, row * 2 / 3, 0);
                picture = GrayImage::new(width, row * rows);
                for i in 0..rows {
                    let part = imageops::crop_imm(&long, i * width, 0, width, row).to_image();
                    place(&mut picture, &part, 0., i64::from(i * row));
                }
                copies
            }
            _ => {
                let slot = (1. / lines.len() as f32).min(TALLEST) * height as f32;
                let top = (height as f32 - slot * lines.len() as f32) / 2.;
                for (i, line) in lines.iter().enumerate() {
                    let Some(mut word) = draw(&mut renderer, line, slot as u32) else {
                        continue;
                    };
                    let widest = width * 9 / 10;
                    let mut drop = 0.;
                    if word.width() > widest {
                        let tall = (word.height() * widest / word.width()).max(1);
                        drop = (word.height() - tall) as f32 / 2.;
                        word =
                            imageops::resize(&word, widest, tall, imageops::FilterType::Triangle);
                    }
                    let left = if look == Look::Typewriter {
                        width as f32 * 0.05
                    } else {
                        (width - word.width()) as f32 / 2.
                    };
                    place(
                        &mut picture,
                        &word,
                        left,
                        (top + slot * i as f32 + drop).round() as i64,
                    );
                }
                lines.len() as u32
            }
        };
        let image = RgbaImage::from_fn(picture.width(), picture.height(), |x, y| {
            image::Rgba([255, 255, 255, picture.get_pixel(x, y)[0]])
        });
        Some(Self {
            image: DynamicImage::ImageRgba8(image),
            rows: rows as f32,
            count: count as f32,
        })
    }
}

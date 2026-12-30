//! Fills, outlines and effects of DrawingML shapes, and the pictures for fills that Orbit has no
//! setting for: gradients from a centre, patterns and tiled images.
use super::super::pptx_package::{child, fraction, Theme};
use super::{is, number, Node};
use image::{Rgba, RgbaImage};
use serde_json::{json, Map, Value};

pub(super) enum Paint {
    None,
    Color(String),
    /// Layer fields of a linear gradient or picture.
    Fields(Map<String, Value>),
}

pub fn fill_child<'n>(properties: Node<'n, 'n>) -> Option<Node<'n, 'n>> {
    properties.children().find(|node| {
        node.is_element()
            && matches!(
                node.tag_name().name(),
                "noFill" | "solidFill" | "gradFill" | "pattFill" | "blipFill" | "grpFill"
            )
    })
}

/// Colour stops from 0 to 1, in order.
pub fn stops(fill: Node, theme: &Theme, ph: Option<&str>) -> Vec<(f64, String)> {
    let mut stops = child(fill, "gsLst")
        .into_iter()
        .flat_map(|list| list.children().filter(|node| is(node, "gs")))
        .filter_map(|stop| {
            let position = stop.attribute("pos").and_then(fraction)?;
            Some((position.clamp(0.0, 1.0), theme.color(stop, ph)?))
        })
        .collect::<Vec<_>>();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    stops
}

/// Fields of a linear gradient. DrawingML measures its angle clockwise from left to right.
pub(super) fn linear(fill: Node, stops: &[(f64, String)]) -> Map<String, Value> {
    let angle = number(child(fill, "lin"), "ang").unwrap_or(0.0) / 60_000.0;
    let list = stops
        .iter()
        .map(|(position, color)| format!("{color} {}%", (position * 1000.0).round() / 10.0))
        .collect::<Vec<_>>()
        .join(", ");
    let ends = [stops.first(), stops.last()].map(|stop| stop.map(|(_, color)| color));
    Map::from_iter([
        ("fillType".to_string(), json!("gradient")),
        ("fillEnabled".to_string(), json!(true)),
        (
            "fill".to_string(),
            json!(format!("linear-gradient({}deg, {list})", angle + 90.0)),
        ),
        ("fillColors".to_string(), json!(ends)),
        (
            "fillAngle".to_string(),
            json!((360.0 - angle).rem_euclid(360.0)),
        ),
    ])
}

fn rgba(color: &str) -> [f64; 4] {
    let [blue, green, red, alpha] =
        crate::native_compositor::parse_color(color).unwrap_or([0, 0, 0, 0]);
    [red, green, blue, alpha].map(f64::from)
}

fn pixel(color: [f64; 4]) -> Rgba<u8> {
    Rgba(color.map(|channel| channel.round().clamp(0.0, 255.0) as u8))
}

/// A gradient that runs outward from `fillToRect` as a circle or along the edges.
pub(super) fn radial(fill: Node, stops: &[(f64, String)], (w, h): (u32, u32)) -> RgbaImage {
    let path = child(fill, "path");
    let circle = path.and_then(|path| path.attribute("path")) == Some("circle");
    let focus = path.and_then(|path| child(path, "fillToRect"));
    let side = |name: &str| {
        focus
            .and_then(|focus| focus.attribute(name))
            .and_then(fraction)
            .unwrap_or(0.0)
    };
    let (left, top) = (side("l"), side("t"));
    let (right, bottom) = (1.0 - side("r"), 1.0 - side("b"));
    let stops = stops
        .iter()
        .map(|(position, color)| (*position, rgba(color)))
        .collect::<Vec<_>>();
    // The focus is a point or a small area; everything in it has the first colour.
    let beyond = |value: f64, low: f64, high: f64| {
        if value < low {
            (low - value) / low.max(1e-6)
        } else if value > high {
            (value - high) / (1.0 - high).max(1e-6)
        } else {
            0.0
        }
    };
    // Smooth enough to scale up, and small enough for a slide with many of them.
    let shrink = (512.0 / f64::from(w.max(h).max(1))).min(1.0);
    let size = |value: u32| (f64::from(value) * shrink).round().max(1.0) as u32;
    let (width, height) = (size(w), size(h));
    RgbaImage::from_fn(width, height, |x, y| {
        let x = (f64::from(x) + 0.5) / f64::from(width);
        let y = (f64::from(y) + 0.5) / f64::from(height);
        let at = if circle {
            let (cx, cy) = ((left + right) / 2.0, (top + bottom) / 2.0);
            let distance =
                |x: f64, y: f64| ((x - cx) * f64::from(w)).hypot((y - cy) * f64::from(h));
            let farthest = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
                .into_iter()
                .map(|(x, y)| distance(x, y))
                .fold(1e-6, f64::max);
            distance(x, y) / farthest
        } else {
            beyond(x, left, right).max(beyond(y, top, bottom))
        };
        let next = stops.partition_point(|stop| stop.0 <= at);
        let (Some(before), Some(after)) = (
            stops.get(next.saturating_sub(1)),
            stops.get(next.min(stops.len().saturating_sub(1))),
        ) else {
            return Rgba([0; 4]);
        };
        let span = after.0 - before.0;
        let amount = if span <= 0.0 {
            0.0
        } else {
            ((at - before.0) / span).clamp(0.0, 1.0)
        };
        pixel(std::array::from_fn(|channel| {
            before.1[channel] + (after.1[channel] - before.1[channel]) * amount
        }))
    })
}

/// Whether the foreground covers a cell of the 8 by 8 pattern `name`.
fn pattern(name: &str, x: u32, y: u32) -> Option<bool> {
    const BAYER: [[u32; 8]; 8] = [
        [0, 32, 8, 40, 2, 34, 10, 42],
        [48, 16, 56, 24, 50, 18, 58, 26],
        [12, 44, 4, 36, 14, 46, 6, 38],
        [60, 28, 52, 20, 62, 30, 54, 22],
        [3, 35, 11, 43, 1, 33, 9, 41],
        [51, 19, 59, 27, 49, 17, 57, 25],
        [15, 47, 7, 39, 13, 45, 5, 37],
        [63, 31, 55, 23, 61, 29, 53, 21],
    ];
    let (x, y) = (x % 8, y % 8);
    if let Some(percent) = name.strip_prefix("pct") {
        return Some(BAYER[y as usize][x as usize] * 100 < percent.parse::<u32>().ok()? * 64);
    }
    let (down, up) = ((x + 8 - y) % 8, (x + y) % 8);
    Some(match name {
        "horz" => y == 0,
        "vert" => x == 0,
        "ltHorz" => y % 4 == 0,
        "ltVert" => x % 4 == 0,
        "narHorz" => y % 2 == 0,
        "narVert" => x % 2 == 0,
        "dkHorz" => y % 4 < 2,
        "dkVert" => x % 4 < 2,
        "dashHorz" => (y == 0 && x < 4) || (y == 4 && x >= 4),
        "dashVert" => (x == 0 && y < 4) || (x == 4 && y >= 4),
        "cross" | "lgGrid" => x == 0 || y == 0,
        "smGrid" => x % 4 == 0 || y % 4 == 0,
        "dotGrid" => (y == 0 && x % 2 == 0) || (x == 0 && y % 2 == 0),
        "dnDiag" => down == 0,
        "upDiag" => up == 7,
        "ltDnDiag" => down % 4 == 0,
        "ltUpDiag" => up % 4 == 3,
        "dkDnDiag" => down % 4 < 2,
        "dkUpDiag" => up % 4 < 2,
        "wdDnDiag" => down < 3,
        "wdUpDiag" => up < 3,
        "dashDnDiag" => down % 4 == 0 && y < 4,
        "dashUpDiag" => up % 4 == 3 && y < 4,
        "diagCross" | "openDmnd" => down == 0 || up == 7,
        "dotDmnd" => (down == 0 || up == 7) && x % 2 == 0,
        "solidDmnd" => x.abs_diff(4) + y.abs_diff(4) < 4,
        "smCheck" => (x / 2 + y / 2) % 2 == 0,
        "lgCheck" => (x / 4 + y / 4) % 2 == 0,
        "trellis" => y % 2 == 0 || (x + y) % 4 == 1,
        "zigZag" => y % 4 == x.min(7 - x) % 4,
        "wave" => y % 4 == [1, 0, 0, 1, 2, 3, 3, 2][x as usize],
        "horzBrick" => y % 4 == 0 || x == if y < 4 { 0 } else { 4 },
        "diagBrick" => up == 7 || (down == 0 && y < 4),
        _ => return None,
    })
}

/// `cell` is the size of a pattern dot in pixels. Also tells whether the pattern is a known one.
pub(super) fn patterned(
    fill: Node,
    theme: &Theme,
    ph: Option<&str>,
    (w, h): (u32, u32),
    cell: f64,
) -> (RgbaImage, bool) {
    let color = |name: &str, default: &str| {
        child(fill, name)
            .and_then(|node| theme.color(node, ph))
            .map_or_else(|| rgba(default), |color| rgba(&color))
    };
    let (front, back) = (color("fgClr", "#000000"), color("bgClr", "#FFFFFF"));
    let name = fill.attribute("prst").unwrap_or("pct50");
    let known = pattern(name, 0, 0).is_some();
    let name = if known { name } else { "pct50" };
    let at = |value: u32| (f64::from(value) / cell.max(1.0)) as u32;
    let image = RgbaImage::from_fn(w, h, |x, y| {
        pixel(if pattern(name, at(x), at(y)) == Some(true) {
            front
        } else {
            back
        })
    });
    (image, known)
}

/// Repeats `tile` over the area from its top left corner. `dpi` converts image to slide pixels.
pub(super) fn tiled(tile: &RgbaImage, node: Node, (w, h): (u32, u32), pixel: f64) -> RgbaImage {
    let factor = |name: &str| node.attribute(name).and_then(fraction).unwrap_or(1.0);
    let step = |size: u32, name: &str| (f64::from(size) * factor(name).abs() * pixel).max(1.0);
    let (tw, th) = (step(tile.width(), "sx"), step(tile.height(), "sy"));
    let tile = image::imageops::resize(
        tile,
        tw.round().clamp(1.0, 8192.0) as u32,
        th.round().clamp(1.0, 8192.0) as u32,
        image::imageops::FilterType::Triangle,
    );
    // The alignment names the corner or edge that the first tile touches.
    let align = node.attribute("algn").unwrap_or("tl");
    let start = |size: u32, tile: u32, near: bool, far: bool| {
        let free = i64::from(size) - i64::from(tile);
        if near {
            0
        } else if far {
            free
        } else {
            free / 2
        }
    };
    let left = start(w, tile.width(), align.ends_with('l'), align.ends_with('r'));
    let top = start(
        h,
        tile.height(),
        align.starts_with('t'),
        align.starts_with('b'),
    );
    let flip = node.attribute("flip").unwrap_or("none");
    let source = |value: u32, start: i64, size: u32, mirrored: bool| {
        let offset = i64::from(value) - start;
        let size = i64::from(size);
        let inside = offset.rem_euclid(size);
        if mirrored && offset.div_euclid(size) % 2 != 0 {
            (size - 1 - inside) as u32
        } else {
            inside as u32
        }
    };
    RgbaImage::from_fn(w, h, |x, y| {
        *tile.get_pixel(
            source(x, left, tile.width(), flip.contains('x')),
            source(y, top, tile.height(), flip.contains('y')),
        )
    })
}

/// Colour changes that PowerPoint applies to a picture when it is shown.
pub(super) fn recolor(blip: Node, theme: &Theme, image: &mut RgbaImage) {
    for effect in blip.children().filter(Node::is_element) {
        let part = |name: &str| effect.attribute(name).and_then(fraction).unwrap_or(0.0);
        let light = |[r, g, b, _]: [u8; 4]| {
            (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)) / 255.0
        };
        let change: Box<dyn Fn([u8; 4]) -> [f64; 4]> = match effect.tag_name().name() {
            "grayscl" => Box::new(move |p| {
                let value = light(p) * 255.0;
                [value, value, value, f64::from(p[3])]
            }),
            "biLevel" => {
                let threshold = part("thresh");
                Box::new(move |p| {
                    let value = if light(p) >= threshold { 255.0 } else { 0.0 };
                    [value, value, value, f64::from(p[3])]
                })
            }
            "lum" => {
                let (bright, contrast) = (part("bright"), part("contrast"));
                let slope = if contrast >= 1.0 {
                    255.0
                } else if contrast > 0.0 {
                    1.0 / (1.0 - contrast)
                } else {
                    1.0 + contrast
                };
                Box::new(move |p| {
                    let change = |value: u8| {
                        ((f64::from(value) / 255.0 - 0.5) * slope + 0.5 + bright) * 255.0
                    };
                    [change(p[0]), change(p[1]), change(p[2]), f64::from(p[3])]
                })
            }
            "duotone" => {
                let colors = effect
                    .children()
                    .filter(Node::is_element)
                    .filter_map(|node| color_of(node, theme))
                    .collect::<Vec<_>>();
                let [dark, bright] = colors[..] else { continue };
                Box::new(move |p| {
                    let at = light(p);
                    std::array::from_fn(|channel| match channel {
                        3 => f64::from(p[3]),
                        _ => dark[channel] + (bright[channel] - dark[channel]) * at,
                    })
                })
            }
            "clrChange" => {
                let end = |name| child(effect, name).and_then(|node| theme.color(node, None));
                let (Some(from), Some(to)) = (end("clrFrom"), end("clrTo")) else {
                    continue;
                };
                let (from, to) = (rgba(&from), rgba(&to));
                Box::new(move |p| {
                    let p = p.map(f64::from);
                    if (0..3).all(|channel| (p[channel] - from[channel]).abs() <= 2.0) {
                        to
                    } else {
                        p
                    }
                })
            }
            _ => continue,
        };
        for point in image.pixels_mut() {
            *point = pixel(change(point.0));
        }
    }
}

/// The colours of a duotone are direct children, so each is read through a stand-in parent.
fn color_of(node: Node, theme: &Theme) -> Option<[f64; 4]> {
    theme.direct_color(node, None).map(|color| rgba(&color))
}

pub(super) fn is_recolored(blip: Node) -> bool {
    blip.children().any(|node| {
        node.is_element()
            && matches!(
                node.tag_name().name(),
                "grayscl" | "biLevel" | "lum" | "duotone" | "clrChange"
            )
    })
}

/// Shadow, glow and soft edge as layer fields, with the names of the effects that are lost.
pub(super) fn effects(
    list: Node,
    theme: &Theme,
    ph: Option<&str>,
    size: (f64, f64),
    rotation: f64,
    scale: f64,
) -> (Map<String, Value>, Vec<&'static str>) {
    let mut fields = Map::new();
    let mut lost = Vec::new();
    let mut shadow = |node: Node, distance: f64, angle: f64, blur: f64| {
        let color = theme
            .color(node, ph)
            .unwrap_or_else(|| "#00000080".to_string());
        let alpha = rgba(&color)[3] / 255.0;
        fields.extend([
            ("shadowEnabled".to_string(), json!(true)),
            (
                "shadowColor".to_string(),
                json!(&color[..7.min(color.len())]),
            ),
            (
                "shadowOpacity".to_string(),
                json!((alpha * 1000.0).round() / 10.0),
            ),
            ("shadowOffset".to_string(), json!(distance.round())),
            ("shadowAngle".to_string(), json!(angle.rem_euclid(360.0))),
            ("shadowBlur".to_string(), json!(blur.round())),
        ]);
    };
    for node in list.children().filter(Node::is_element) {
        let length =
            |name: &str| (number(Some(node), name).unwrap_or(0.0) * scale).clamp(0.0, 1000.0);
        match node.tag_name().name() {
            "outerShdw" | "prstShdw" => {
                let direction = number(Some(node), "dir").unwrap_or(0.0) / 60_000.0;
                let turned = if node.attribute("rotWithShape") == Some("0") {
                    rotation
                } else {
                    0.0
                };
                shadow(
                    node,
                    length("dist"),
                    turned - direction,
                    length("blurRad") / 2.0,
                );
            }
            // A glow is a shadow of the shape right behind it.
            "glow" => shadow(node, 0.0, 0.0, length("rad")),
            "innerShdw" => lost.push("inner shadow"),
            "reflection" => lost.push("reflection"),
            "softEdge" | "blur" => {}
            _ => {}
        }
    }
    if let Some(radius) = number(child(list, "softEdge"), "rad") {
        // Inverse of the feather width, `size * (0.29 + 0.17 p) * p`.
        let share = (radius * scale / size.0.min(size.1).max(1.0)).clamp(0.0, 0.46);
        let amount = ((0.29f64.powi(2) + 4.0 * 0.17 * share).sqrt() - 0.29) / 0.34;
        fields.insert("featheringEnabled".into(), json!(true));
        fields.insert("featheringStyle".into(), json!("inside"));
        fields.insert(
            "featheringAmount".into(),
            json!((amount * 100.0).round().clamp(0.0, 100.0)),
        );
    }
    (fields, lost)
}

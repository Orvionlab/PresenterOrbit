//! Text shapes of a slide: resolves paragraph/run formatting through the
//! shape, layout placeholder, master placeholder and master text styles.

use super::pptx_package::{child, children, Report, Theme};
use crate::native_render::NativeRenderRuntime;
use roxmltree::Node;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// Nodes a placeholder inherits text properties from, nearest first.
#[derive(Default)]
pub struct Inherited<'a> {
    pub layout: Option<Node<'a, 'a>>,
    pub master: Option<Node<'a, 'a>>,
    pub styles: Option<Node<'a, 'a>>,
}

pub struct TextContent {
    pub text: String,
    pub runs: Option<Vec<Value>>,
    pub style: Value,
}

#[derive(Clone, PartialEq)]
struct Style {
    size: f64,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    spacing: f64,
    color: Option<String>,
    family: Option<String>,
}

fn flag(value: Option<&str>) -> Option<bool> {
    value.map(|value| matches!(value, "1" | "true"))
}

fn attribute<'a>(nodes: &[Node<'a, 'a>], name: &str) -> Option<&'a str> {
    nodes.iter().find_map(|node| node.attribute(name))
}

fn run_style(
    properties: Option<Node<'_, '_>>,
    levels: &[Node<'_, '_>],
    theme: &Theme,
    scale: f64,
) -> Style {
    let sources: Vec<Node> = properties
        .into_iter()
        .chain(levels.iter().filter_map(|level| child(*level, "defRPr")))
        .collect();
    let points = attribute(&sources, "sz")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(1800.0)
        / 100.0;
    Style {
        size: (points * scale * 10.0).round() / 10.0,
        bold: flag(attribute(&sources, "b")).unwrap_or(false),
        italic: flag(attribute(&sources, "i")).unwrap_or(false),
        underline: attribute(&sources, "u").is_some_and(|value| value != "none"),
        strike: attribute(&sources, "strike").is_some_and(|value| value != "noStrike"),
        spacing: attribute(&sources, "spc")
            .and_then(|value| value.parse::<f64>().ok())
            .map_or(0.0, |value| (value / 100.0 * scale * 10.0).round() / 10.0),
        color: sources
            .iter()
            .find_map(|node| child(*node, "solidFill"))
            .and_then(|fill| theme.color(fill)),
        family: sources
            .iter()
            .find_map(|node| child(*node, "latin"))
            .and_then(|latin| latin.attribute("typeface"))
            .map(|typeface| theme.font(typeface)),
    }
}

fn alignment(value: &str) -> &'static str {
    match value {
        "ctr" => "center",
        "r" => "right",
        "just" | "justLow" | "dist" | "thaiDist" => "justify",
        _ => "left",
    }
}

fn anchor(shape: Option<Node<'_, '_>>) -> Option<&'static str> {
    let body = child(child(shape?, "txBody")?, "bodyPr")?;
    body.attribute("anchor").map(|value| match value {
        "ctr" => "middle",
        "b" => "bottom",
        _ => "top",
    })
}

/// Plain text of a text body; paragraphs and line breaks both become `\n`.
pub fn plain_text(body: Node<'_, '_>) -> String {
    children(body, "p")
        .map(|paragraph| {
            paragraph
                .children()
                .filter(Node::is_element)
                .filter_map(|run| match run.tag_name().name() {
                    "r" | "fld" => child(run, "t")
                        .and_then(|text| text.text())
                        .map(str::to_string),
                    "br" => Some("\n".to_string()),
                    _ => None,
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn marker(
    levels: &[Node<'_, '_>],
    level: usize,
    counters: &mut [Option<(String, i64)>; 9],
) -> Result<Option<String>, String> {
    use crate::native_text_list::{format_number, ListStyle};
    counters[level + 1..].fill(None);
    let previous = counters[level].take();
    let Some(node) = levels.iter().find_map(|p| {
        p.children().find(|n| {
            matches!(
                n.tag_name().name(),
                "buChar" | "buAutoNum" | "buNone" | "buBlip"
            )
        })
    }) else {
        return Ok(None);
    };
    let mark = match node.tag_name().name() {
        "buNone" => return Ok(None),
        "buChar" => match node.attribute("char").ok_or("missing bullet character")? {
            "\u{f0b7}" => "\u{2022}".into(),
            "\u{f0a7}" => "\u{25aa}".into(),
            "\u{f0fc}" => "\u{2713}".into(),
            symbol => symbol.to_string(),
        },
        "buAutoNum" => {
            let kind = node.attribute("type").ok_or("missing numbering type")?;
            let style = if kind.starts_with("alphaLc") {
                ListStyle::LowerAlpha
            } else if kind.starts_with("alphaUc") {
                ListStyle::UpperAlpha
            } else if kind.starts_with("romanLc") {
                ListStyle::LowerRoman
            } else if kind.starts_with("romanUc") {
                ListStyle::UpperRoman
            } else if kind.starts_with("arabic") {
                ListStyle::Decimal
            } else {
                return Err(format!("unsupported numbering type {kind}"));
            };
            let start = node
                .attribute("startAt")
                .map(|v| v.parse::<u16>())
                .transpose()
                .map_err(|_| "invalid numbering start")?
                .unwrap_or(1);
            let number = match previous {
                Some((last, n)) if last == kind && (start == 1 || n >= i64::from(start)) => n + 1,
                _ => i64::from(start),
            };
            let value = format_number(style, number);
            let mark = if kind.ends_with("ParenBoth") {
                format!("({value})")
            } else if kind.ends_with("ParenR") {
                format!("{value})")
            } else if kind.ends_with("Period") {
                format!("{value}.")
            } else if kind.ends_with("Plain") {
                value
            } else {
                return Err(format!("unsupported numbering type {kind}"));
            };
            counters[level] = Some((kind.to_string(), number));
            mark
        }
        _ => return Err("picture bullets are unsupported".into()),
    };
    Ok(Some(format!("{}{mark} ", "    ".repeat(level))))
}

pub fn convert<'a>(
    shape: Node<'a, 'a>,
    inherited: &Inherited<'a>,
    theme: &Theme,
    px_per_pt: f64,
    report: &mut Report,
    at: &str,
) -> Option<TextContent> {
    let body = child(shape, "txBody")?;
    let list_styles = [
        Some(body),
        inherited.layout.and_then(|sp| child(sp, "txBody")),
        inherited.master.and_then(|sp| child(sp, "txBody")),
    ]
    .into_iter()
    .flatten()
    .filter_map(|body| child(body, "lstStyle"))
    .chain(inherited.styles)
    .collect::<Vec<_>>();
    let font_scale = child(body, "bodyPr")
        .and_then(|properties| child(properties, "normAutofit"))
        .and_then(|fit| fit.attribute("fontScale"))
        .and_then(|value| value.parse::<f64>().ok())
        .map_or(1.0, |value| value / 100_000.0);
    let scale = px_per_pt * font_scale;
    let mut runs: Vec<(String, Style)> = Vec::new();
    let mut alignments = Vec::new();
    let mut line_height = None;
    let mut counters = Default::default();
    for (index, paragraph) in children(body, "p").enumerate() {
        let properties = child(paragraph, "pPr");
        let level = properties
            .and_then(|node| node.attribute("lvl"))
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0)
            .min(8);
        let levels = list_styles
            .iter()
            .filter_map(|styles| child(*styles, &format!("lvl{}pPr", level + 1)))
            .collect::<Vec<_>>();
        let own = properties
            .into_iter()
            .chain(levels.iter().copied())
            .collect::<Vec<_>>();
        // One text box has one line height, so the first exact spacing applies throughout.
        line_height = line_height.or_else(|| {
            own.iter()
                .find_map(|node| child(*node, "lnSpc"))
                .and_then(|spacing| child(spacing, "spcPts"))
                .and_then(|points| points.attribute("val")?.parse::<f64>().ok())
                .map(|points| points / 100.0 * scale)
                .filter(|height| (1.0..=1000.0).contains(height))
        });
        alignments.push(alignment(attribute(&own, "algn").unwrap_or("l")));
        if index > 0 {
            let style = runs.last().map_or_else(
                || run_style(None, &own, theme, scale),
                |(_, style)| style.clone(),
            );
            runs.push(("\n".to_string(), style));
        }
        let first_run = runs.len();
        for run in paragraph.children().filter(Node::is_element) {
            let text = match run.tag_name().name() {
                "r" | "fld" => child(run, "t")
                    .and_then(|text| text.text())
                    .unwrap_or_default(),
                "br" => "\n",
                _ => continue,
            };
            runs.push((
                text.to_string(),
                run_style(child(run, "rPr"), &own, theme, scale),
            ));
        }
        if runs[first_run..]
            .iter()
            .any(|(text, _)| !text.trim().is_empty())
        {
            match marker(&own, level, &mut counters) {
                Ok(Some(mark)) => runs[first_run].0.insert_str(0, &mark),
                Ok(None) => {}
                Err(message) => report.push(format!("{at}: {message}")),
            }
        }
    }
    let mut merged: Vec<(String, Style)> = Vec::new();
    for (text, style) in runs {
        match merged.last_mut() {
            Some((previous, last)) if *last == style => previous.push_str(&text),
            _ => merged.push((text, style)),
        }
    }
    let text = merged
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<String>();
    if text.trim().is_empty() {
        return None;
    }
    let first = merged[0].1.clone();
    if alignments.iter().any(|value| *value != alignments[0]) {
        report.push(format!(
            "{at}: paragraph alignment varies inside one text box; the first paragraph is used"
        ));
    }
    let vertical = [Some(shape), inherited.layout, inherited.master]
        .into_iter()
        .find_map(anchor)
        .unwrap_or("top");
    let mut style = Map::new();
    style.insert("fontSize".into(), json!(first.size));
    style.insert("bold".into(), json!(first.bold));
    style.insert("italic".into(), json!(first.italic));
    style.insert("underline".into(), json!(first.underline));
    style.insert("strikethrough".into(), json!(first.strike));
    style.insert("textHorizontalAlign".into(), json!(alignments[0]));
    style.insert("textVerticalAlign".into(), json!(vertical));
    if first.spacing != 0.0 {
        style.insert("letterSpacing".into(), json!(first.spacing));
    }
    if let Some(height) = line_height {
        style.insert("textMinimumLineHeight".into(), json!(height));
        style.insert("textMaximumLineHeight".into(), json!(height));
    }
    if let Some(color) = &first.color {
        style.insert("textColor".into(), json!(color));
    }
    if let Some(family) = first.family.as_ref().filter(|family| !family.is_empty()) {
        style.insert("fontFamily".into(), json!(family));
    }
    let runs = (merged.len() > 1).then(|| {
        merged
            .iter()
            .map(|(text, style)| {
                let mut value = json!({
                    "bold": style.bold, "italic": style.italic,
                    "underline": style.underline, "strikethrough": style.strike
                });
                if style.size != first.size {
                    value["fontSize"] = json!(style.size);
                }
                if style.spacing != first.spacing {
                    value["letterSpacing"] = json!(style.spacing);
                }
                if let Some(family) = &style.family {
                    value["fontFamily"] = json!(family);
                }
                if let Some(color) = &style.color {
                    value["textColor"] = json!(color);
                }
                json!({ "text": text, "style": value })
            })
            .collect()
    });
    Some(TextContent {
        text,
        runs,
        style: Value::Object(style),
    })
}

/// Orbit cuts text off at its box and PowerPoint does not, so imported text is made to fit.
pub struct Fitter {
    renderer: NativeRenderRuntime,
    families: Vec<String>,
    /// Embedded font families per lowercase typeface.
    embedded: HashMap<String, String>,
}

impl Fitter {
    pub fn new(embedded: HashMap<String, String>) -> Self {
        Self {
            renderer: NativeRenderRuntime::new(),
            families: crate::native_fonts::installed_font_families(),
            embedded,
        }
    }

    fn fits(&mut self, layer: &Value, height: f64) -> bool {
        let mut style = layer["textStyle"].as_object().cloned().unwrap_or_default();
        style.insert("_fontScale".into(), json!(1.0));
        if let Some(runs) = layer.get("textRuns") {
            style.insert("_textRuns".into(), runs.clone());
        }
        self.renderer.text_fits_box(
            layer["text"].as_str().unwrap_or_default(),
            layer["bounds"]["width"].as_f64().unwrap_or_default() as usize,
            height as usize,
            style["fontSize"].as_f64().unwrap_or_default() as f32,
            &style,
        )
    }

    /// Shrinks text that a substitute font made too large, then grows a box that is still too small.
    pub fn fit(&mut self, layer: &mut Value, report: &mut Report) {
        let mut missing = Vec::new();
        for_each_style(layer, |style| {
            let Some(family) = style["fontFamily"].as_str() else {
                return;
            };
            // Renderers match a family by its exact spelling.
            let available = self.embedded.get(&family.to_lowercase()).or_else(|| {
                self.families
                    .iter()
                    .find(|installed| installed.eq_ignore_ascii_case(family))
            });
            match available {
                Some(available) => style["fontFamily"] = json!(available),
                None => missing.push(family.to_string()),
            }
        });
        missing.sort();
        missing.dedup();
        for family in &missing {
            report.push(format!(
                "font {family} is not installed on this computer; another font is used"
            ));
        }
        let height = layer["bounds"]["height"].as_f64().unwrap_or_default();
        if !missing.is_empty() {
            let smaller = (50..=100)
                .rev()
                .step_by(5)
                .map(|percent| scaled(layer, f64::from(percent) / 100.0))
                .find(|smaller| self.fits(smaller, height));
            if let Some(smaller) = smaller {
                *layer = smaller;
            }
        }
        let mut high = height;
        if !self.fits(layer, height) {
            let mut low = height;
            high = 16384.0;
            while high - low > 1.0 {
                let middle = ((low + high) / 2.0).round();
                if self.fits(layer, middle) {
                    high = middle;
                } else {
                    low = middle;
                }
            }
        }
        // Letters reach outside an exact line height, so the box needs room for their descenders.
        let style = &layer["textStyle"];
        if let (Some(line), Some(size)) = (
            style["textMaximumLineHeight"].as_f64(),
            style["fontSize"].as_f64(),
        ) {
            if style["textVerticalAlign"] != "bottom" {
                high += (size * 1.5 - line).max(0.0).round();
            }
        }
        // The aligned edge stays where it was, also in a box that turns around its centre.
        let grown = high - height;
        let shift = match layer["textStyle"]["textVerticalAlign"].as_str() {
            Some("middle") => 0.0,
            Some("bottom") => -grown / 2.0,
            _ => grown / 2.0,
        };
        let (sin, cos) = layer["rotation"]
            .as_f64()
            .unwrap_or(0.0)
            .to_radians()
            .sin_cos();
        let bounds = &mut layer["bounds"];
        let x = bounds["x"].as_f64().unwrap_or_default() - shift * sin;
        let y = bounds["y"].as_f64().unwrap_or_default() + shift * cos - grown / 2.0;
        bounds["x"] = json!(x.round());
        bounds["y"] = json!(y.round());
        bounds["height"] = json!(high);
    }
}

fn for_each_style(layer: &mut Value, mut change: impl FnMut(&mut Value)) {
    change(&mut layer["textStyle"]);
    for run in layer
        .get_mut("textRuns")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        change(&mut run["style"]);
    }
}

fn scaled(layer: &Value, factor: f64) -> Value {
    let mut layer = layer.clone();
    for_each_style(&mut layer, |style| {
        for key in [
            "fontSize",
            "letterSpacing",
            "textMinimumLineHeight",
            "textMaximumLineHeight",
        ] {
            if let Some(size) = style[key].as_f64() {
                style[key] = json!((size * factor * 10.0).round() / 10.0);
            }
        }
    });
    layer
}

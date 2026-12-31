//! Text of shapes and table cells: resolves paragraph and run formatting through the shape, its
//! layout and master placeholders and the text styles of the master and presentation.

use super::pptx_package::{child, children, fraction, real, Report, Theme};
use super::pptx_slide::{number, Rect};
use crate::native_render::NativeRenderRuntime;
use roxmltree::Node;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// Distance between lines in PowerPoint, as a multiple of the font size.
const LINE_HEIGHT: f64 = 1.2;

/// Text formatting that a shape or table style gives below its own list styles.
#[derive(Default)]
pub struct Fallback {
    pub color: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
}

/// Where a text body gets its formatting from.
pub struct Source<'n> {
    pub body: Node<'n, 'n>,
    /// List styles of the shape and its placeholders, nearest first.
    pub near: Vec<Node<'n, 'n>>,
    pub fallback: Fallback,
    /// List styles of the master and presentation.
    pub far: Vec<Node<'n, 'n>>,
    pub slide: usize,
    /// Pixels per EMU.
    pub scale: f64,
    pub frame: Frame,
}

/// How a text body sits in its box.
pub struct Frame {
    /// Left, top, right and bottom margins in pixels.
    pub margins: [f64; 4],
    pub anchor: &'static str,
    /// Degrees that the lines are turned.
    pub turn: f64,
    pub wrap: bool,
    font_scale: f64,
    line_reduction: f64,
    centered: bool,
}

impl Frame {
    fn turn(vertical: &str) -> f64 {
        match vertical {
            "horz" => 0.0,
            "vert270" => -90.0,
            _ => 90.0,
        }
    }

    pub fn turn_of(cell: Option<Node>) -> f64 {
        let vertical = cell.and_then(|cell| cell.attribute("vert"));
        Self::turn(vertical.unwrap_or("horz"))
    }

    /// `properties` are the `bodyPr` elements that apply, nearest first, or one `tcPr`.
    pub fn new(properties: &[Node], scale: f64, report: &mut Report, at: &str) -> Self {
        let value = |name: &str| attribute(properties, name);
        let margin = |names: [&str; 2], default: f64| {
            let own = names.into_iter().find_map(|name| real(value(name)?));
            (own.unwrap_or(default) * scale).clamp(0.0, 10_000.0)
        };
        let vertical = value("vert").unwrap_or("horz");
        let fit = properties.iter().find_map(|node| {
            node.children()
                .find(|fit| fit.is_element() && fit.tag_name().name().ends_with("utofit"))
        });
        let share = |name: &str| fit.and_then(|fit| fit.attribute(name)).and_then(fraction);
        let columns = value("numCol").and_then(|value| value.parse::<u32>().ok());
        if columns.is_some_and(|columns| columns > 1) {
            report.push(format!("{at}: text columns are imported as one column"));
        }
        if vertical.starts_with("wordArt") {
            report.push(format!("{at}: stacked letters are imported as turned text"));
        }
        let warp = properties
            .iter()
            .find_map(|node| child(*node, "prstTxWarp"));
        if warp
            .and_then(|warp| warp.attribute("prst"))
            .is_some_and(|name| !matches!(name, "textNoShape" | "textPlain"))
        {
            report.push(format!(
                "{at}: curved WordArt text is imported as straight text"
            ));
        }
        Self {
            margins: [
                margin(["lIns", "marL"], 91_440.0),
                margin(["tIns", "marT"], 45_720.0),
                margin(["rIns", "marR"], 91_440.0),
                margin(["bIns", "marB"], 45_720.0),
            ],
            anchor: match value("anchor") {
                Some("ctr") => "middle",
                Some("b") => "bottom",
                _ => "top",
            },
            turn: Self::turn(vertical),
            wrap: value("wrap") != Some("none"),
            font_scale: share("fontScale").unwrap_or(1.0),
            line_reduction: share("lnSpcReduction").unwrap_or(0.0),
            centered: flag(value("anchorCtr")) == Some(true),
        }
    }
}

pub struct TextContent {
    pub text: String,
    pub runs: Option<Vec<Value>>,
    pub style: Map<String, Value>,
}

#[derive(Clone, PartialEq)]
struct Style {
    size: f64,
    /// Everything besides the size, as the fields of a text run.
    fields: Map<String, Value>,
}

fn flag(value: Option<&str>) -> Option<bool> {
    value.map(|value| matches!(value, "1" | "true"))
}

fn attribute<'a>(nodes: &[Node<'a, 'a>], name: &str) -> Option<&'a str> {
    nodes.iter().find_map(|node| node.attribute(name))
}

fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn stroke_fields(line: Node, theme: &Theme, scale: f64) -> Option<Map<String, Value>> {
    let color = theme.color(child(line, "solidFill")?, None)?;
    let width = number(Some(line), "w").unwrap_or(9525.0) * scale;
    Some(Map::from_iter([
        ("strokeEnabled".to_string(), json!(true)),
        ("strokeColor".to_string(), json!(color)),
        ("strokeWidth".to_string(), json!(tenth(width.max(1.0)))),
    ]))
}

/// `own` are the properties of the run; `near` and `far` the paragraph levels around the fallback.
fn run_style(
    own: Option<Node>,
    near: &[Node],
    far: &[Node],
    source: &Source,
    theme: &Theme,
    report: &mut Report,
) -> Style {
    let near = own
        .into_iter()
        .chain(near.iter().filter_map(|level| child(*level, "defRPr")))
        .collect::<Vec<_>>();
    let far = far
        .iter()
        .filter_map(|level| child(*level, "defRPr"))
        .collect::<Vec<_>>();
    let all = near.iter().chain(&far).copied().collect::<Vec<_>>();
    let scale = source.scale;
    let point = 12_700.0 * scale * source.frame.font_scale;
    let points = attribute(&all, "sz").and_then(real).unwrap_or(1800.0) / 100.0;
    let switch = |name: &str, fallback: Option<bool>| {
        flag(attribute(&near, name))
            .or(fallback)
            .or_else(|| flag(attribute(&far, name)))
            .unwrap_or(false)
    };
    let mut fields = Map::from_iter([
        ("bold".to_string(), json!(switch("b", source.fallback.bold))),
        (
            "italic".to_string(),
            json!(switch("i", source.fallback.italic)),
        ),
    ]);
    let color_of = |nodes: &[Node]| {
        nodes.iter().find_map(|node| {
            let fill = super::pptx_slide::paint::fill_child(*node)?;
            match fill.tag_name().name() {
                "noFill" => Some("#00000000".to_string()),
                "gradFill" => {
                    let stops = super::pptx_slide::paint::stops(fill, theme, None);
                    Some(stops.get(stops.len() / 2)?.1.clone())
                }
                "pattFill" => theme.color(child(fill, "fgClr")?, None),
                _ => theme.color(fill, None),
            }
        })
    };
    let link = own.and_then(|own| child(own, "hlinkClick")).filter(|link| {
        !link
            .descendants()
            .any(|node| node.attribute("val") == Some("tx"))
    });
    let color = link
        .and_then(|_| theme.named("hlink"))
        .or_else(|| color_of(&near))
        .or_else(|| source.fallback.color.clone())
        .or_else(|| color_of(&far))
        .or_else(|| theme.named("tx1"))
        .unwrap_or_else(|| "#000000".into());
    fields.insert("textColor".into(), json!(color));
    let decorated = |name: &str, none: &str| attribute(&all, name).is_some_and(|v| v != none);
    fields.insert(
        "underline".into(),
        json!(link.is_some() || decorated("u", "none")),
    );
    fields.insert(
        "strikethrough".into(),
        json!(decorated("strike", "noStrike")),
    );
    let family = all
        .iter()
        .find_map(|node| child(*node, "latin"))
        .and_then(|latin| latin.attribute("typeface"))
        .map(|typeface| theme.font(typeface))
        .or_else(|| theme.paragraph_font("minor"))
        .filter(|family| !family.is_empty());
    if let Some(family) = family {
        fields.insert("fontFamily".into(), json!(family));
    }
    let spacing = attribute(&all, "spc").and_then(real).map_or(0.0, |value| {
        tenth(value / 100.0 * point).clamp(-1000.0, 1000.0)
    });
    fields.insert("letterSpacing".into(), json!(spacing));
    match attribute(&all, "cap") {
        Some("all") => {
            fields.insert("capitalization".into(), json!("All Caps"));
        }
        Some("small") => {
            fields.insert("capitalization".into(), json!("Small Caps"));
        }
        _ => {}
    }
    let baseline = attribute(&all, "baseline")
        .and_then(fraction)
        .unwrap_or(0.0);
    if baseline != 0.0 {
        fields.insert(
            "superscript".into(),
            json!(if baseline > 0.0 { 1 } else { -1 }),
        );
    }
    if let Some(stroke) = all
        .iter()
        .find_map(|node| child(*node, "ln"))
        .and_then(|line| stroke_fields(line, theme, scale))
    {
        fields.extend(stroke);
    }
    if own.is_some_and(|own| child(own, "highlight").is_some()) {
        report.push(format!(
            "slide {}: text highlight colours are not imported",
            source.slide
        ));
    }
    Style {
        size: tenth(points.min(4000.0) * point).clamp(1.0, 8000.0),
        fields,
    }
}

/// Symbol fonts keep pictures at the places of letters; PowerPoint writes its arrows that way.
fn symbol(character: char) -> Option<char> {
    let code = match u32::from(character) {
        code @ 0xF020..=0xF0FF => code - 0xF000,
        code => code,
    };
    Some(match code {
        0x20 => ' ',
        0x4A => '\u{263A}',
        0x4C => '\u{2639}',
        0x6C | 0x9F | 0xB7 => '\u{2022}',
        0x6D | 0xA1 => '\u{25CB}',
        0x6E | 0xA7 => '\u{25AA}',
        0x6F | 0x70 | 0x71 | 0x72 | 0xA8 => '\u{2751}',
        0x73..=0x75 => '\u{25C6}',
        0x76 => '\u{2756}',
        0xAB => '\u{2605}',
        0xD8 => '\u{27A2}',
        0xDF | 0xE7 => '\u{2190}',
        0xE0 | 0xE8 => '\u{2192}',
        0xE1 | 0xE9 => '\u{2191}',
        0xE2 | 0xEA => '\u{2193}',
        0xF0 => '\u{21E8}',
        0xFB => '\u{2717}',
        0xFC => '\u{2713}',
        0xFD => '\u{2612}',
        0xFE => '\u{2611}',
        _ => return None,
    })
}

/// Windows font with the symbols above.
const SYMBOLS: &str = "Segoe UI Symbol";

fn is_symbol_font(name: &str) -> bool {
    name.starts_with("Wingdings") || name == "Symbol" || name == "Webdings"
}

/// Digits and signs above or below the line that every font has as characters of their own.
fn raised(text: &str, up: bool) -> Option<String> {
    text.chars()
        .map(|character| {
            let from = "0123456789+-=()";
            let index = from.chars().position(|digit| digit == character)?;
            let to = if up {
                "\u{2070}\u{b9}\u{b2}\u{b3}\u{2074}\u{2075}\u{2076}\u{2077}\u{2078}\u{2079}\u{207a}\u{207b}\u{207c}\u{207d}\u{207e}"
            } else {
                "\u{2080}\u{2081}\u{2082}\u{2083}\u{2084}\u{2085}\u{2086}\u{2087}\u{2088}\u{2089}\u{208a}\u{208b}\u{208c}\u{208d}\u{208e}"
            };
            to.chars().nth(index)
        })
        .collect()
}

fn alignment(value: &str) -> &'static str {
    match value {
        "ctr" => "center",
        "r" => "right",
        "just" | "justLow" | "dist" | "thaiDist" => "justify",
        _ => "left",
    }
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

/// A bullet or number before a paragraph.
struct Marker {
    text: String,
    /// The list settings that draw the same marker.
    list: Option<Map<String, Value>>,
    color: Option<String>,
    size: f64,
}

fn numbered(kind: &str, number: i64) -> Result<(String, Map<String, Value>), String> {
    use crate::native_text_list::{format_number, ListStyle};
    let (style, name) = if kind.starts_with("alphaLc") {
        (ListStyle::LowerAlpha, "lower-alpha")
    } else if kind.starts_with("alphaUc") {
        (ListStyle::UpperAlpha, "upper-alpha")
    } else if kind.starts_with("romanLc") {
        (ListStyle::LowerRoman, "lower-roman")
    } else if kind.starts_with("romanUc") {
        (ListStyle::UpperRoman, "upper-roman")
    } else if kind.starts_with("arabic") || kind.starts_with("circle") {
        (ListStyle::Decimal, "decimal")
    } else {
        return Err(format!("unsupported numbering type {kind}"));
    };
    let (prefix, postfix) = if kind.ends_with("ParenBoth") {
        ("(", ")")
    } else if kind.ends_with("ParenR") {
        ("", ")")
    } else if kind.ends_with("Period") {
        ("", ".")
    } else {
        ("", "")
    };
    Ok((
        format!("{prefix}{}{postfix}", format_number(style, number)),
        Map::from_iter([
            ("textListStyle".to_string(), json!(name)),
            ("textListPrefix".to_string(), json!(prefix)),
            ("textListPostfix".to_string(), json!(postfix)),
            ("textListStart".to_string(), json!(number)),
        ]),
    ))
}

fn marker(
    levels: &[Node<'_, '_>],
    level: usize,
    counters: &mut [Option<(String, i64)>; 9],
    theme: &Theme,
) -> Result<Option<Marker>, String> {
    counters[level + 1..].fill(None);
    let previous = counters[level].take();
    let find = |names: &[&str]| {
        levels.iter().find_map(|properties| {
            properties
                .children()
                .find(|node| names.contains(&node.tag_name().name()))
        })
    };
    let Some(node) = find(&["buChar", "buAutoNum", "buNone", "buBlip"]) else {
        return Ok(None);
    };
    let (text, list) = match node.tag_name().name() {
        "buNone" => return Ok(None),
        "buChar" => {
            let text = node.attribute("char").ok_or("missing bullet character")?;
            let font = find(&["buFont", "buFontTx"]).and_then(|font| font.attribute("typeface"));
            let private = text.chars().any(|c| ('\u{f020}'..='\u{f0ff}').contains(&c));
            let text = if private || font.is_some_and(is_symbol_font) {
                text.chars()
                    .map(|c| symbol(c).unwrap_or('\u{2022}'))
                    .collect()
            } else {
                text.to_string()
            };
            let name = match text.as_str() {
                "\u{2022}" => Some("disc"),
                "\u{25aa}" => Some("square"),
                "\u{2713}" => Some("check"),
                "\u{25c6}" => Some("diamond"),
                "-" => Some("hyphen"),
                _ => None,
            };
            let list =
                name.map(|name| Map::from_iter([("textListStyle".to_string(), json!(name))]));
            (text, list)
        }
        "buAutoNum" => {
            let kind = node.attribute("type").ok_or("missing numbering type")?;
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
            counters[level] = Some((kind.to_string(), number));
            let (text, list) = numbered(kind, number)?;
            (text, Some(list))
        }
        _ => return Err("picture bullets are imported as round bullets".into()),
    };
    let color = find(&["buClr", "buClrTx"])
        .filter(|node| node.tag_name().name() == "buClr")
        .and_then(|node| theme.color(node, None));
    let size = find(&["buSzPct", "buSzTx", "buSzPts"])
        .filter(|node| node.tag_name().name() == "buSzPct")
        .and_then(|node| node.attribute("val").and_then(fraction))
        .unwrap_or(1.0);
    Ok(Some(Marker {
        text,
        list,
        color,
        size,
    }))
}

struct Paragraph {
    fields: Map<String, Value>,
    runs: Vec<(String, Style)>,
    marker: Option<Marker>,
    /// Style of the paragraph mark, which gives an empty paragraph its height.
    end: Style,
}

fn paragraph(
    node: Node,
    index: usize,
    source: &Source,
    theme: &Theme,
    fitter: &Fitter,
    counters: &mut [Option<(String, i64)>; 9],
    report: &mut Report,
) -> Paragraph {
    let properties = child(node, "pPr");
    let level = properties
        .and_then(|node| node.attribute("lvl"))
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
        .min(8);
    let name = format!("lvl{}pPr", level + 1);
    let [near, far] = [&source.near, &source.far].map(|styles| {
        styles
            .iter()
            .filter_map(|styles| child(*styles, &name))
            .collect::<Vec<_>>()
    });
    let levels = properties
        .into_iter()
        .chain(near.iter().copied())
        .chain(far.iter().copied())
        .collect::<Vec<_>>();
    let end = run_style(
        child(node, "endParaRPr"),
        &near,
        &far,
        source,
        theme,
        report,
    );
    let mut runs = Vec::new();
    for run in node.children().filter(Node::is_element) {
        let text = match run.tag_name().name() {
            "fld" if run.attribute("type") == Some("slidenum") => source.slide.to_string(),
            "r" | "fld" => child(run, "t")
                .and_then(|text| text.text())
                .unwrap_or_default()
                .chars()
                .filter(|c| *c == '\t' || !(c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
                .collect(),
            "br" => "\u{2028}".to_string(),
            _ => continue,
        };
        let own = child(run, "rPr");
        let mut style = run_style(own, &near, &far, source, theme, report);
        let font = own
            .and_then(|own| child(own, "sym").or_else(|| child(own, "latin")))
            .and_then(|font| font.attribute("typeface"));
        let private = |c: char| ('\u{f020}'..='\u{f0ff}').contains(&c);
        let mut text = text;
        if text.chars().any(private)
            || (font.is_some_and(is_symbol_font) && !text.contains('\u{2028}'))
        {
            let known = |c: char| match symbol(c) {
                Some(known) if private(c) || !c.is_alphabetic() || c as u32 > 0x7f => Some(known),
                _ => None,
            };
            if text.chars().any(|c| known(c).is_none()) {
                report.push(format!(
                    "slide {}: some characters of a symbol font are not imported as symbols",
                    source.slide
                ));
            }
            text = text.chars().map(|c| known(c).unwrap_or(c)).collect();
            // Text fonts leave most symbols to a font with coloured emoji.
            if fitter.available(SYMBOLS).is_some() {
                style.fields.insert("fontFamily".into(), json!(SYMBOLS));
            }
        }
        if let Some(position) = style.fields.get("superscript").and_then(Value::as_i64) {
            if let Some(raised) = raised(&text, position > 0) {
                text = raised;
                style.fields.remove("superscript");
            }
        }
        if !text.is_empty() {
            runs.push((text, style));
        }
    }
    let first = runs.first().map_or(&end, |(_, style)| style);
    let spacing = |name: &str, line: f64| {
        let node = levels.iter().find_map(|node| child(*node, name))?;
        let value = |name| child(node, name).and_then(|node| node.attribute("val"));
        value("spcPts")
            .and_then(real)
            .map(|points| (points / 100.0 * 12_700.0 * source.scale, true))
            .or_else(|| Some((value("spcPct").and_then(fraction)? * line, false)))
    };
    let length = |name: &str, low: f64| {
        let value = attribute(&levels, name).and_then(real);
        tenth(value.unwrap_or(0.0) * source.scale).clamp(low, 1000.0)
    };
    let single = first.size * LINE_HEIGHT;
    let base = f64::from(crate::native_text_layout::BASE_LINE_HEIGHT);
    let (line, exact) = spacing("lnSpc", 1.0).unwrap_or((1.0, false));
    let gap = |name| spacing(name, single).map_or(0.0, |(gap, _)| tenth(gap).clamp(0.0, 1000.0));
    let mut align = alignment(attribute(&levels, "algn").unwrap_or("l"));
    if source.frame.centered && align == "left" {
        align = "center";
    }
    let mut multiple = LINE_HEIGHT / base;
    let mut height = 0.0;
    if exact {
        height = tenth(line * source.frame.font_scale).clamp(1.0, 1000.0);
    } else {
        multiple *= (line - source.frame.line_reduction).max(0.1);
    }
    // An empty box has no line to keep open, and text typed into it sets its own line height.
    if runs.is_empty() && !plain_text(source.body).trim().is_empty() {
        height = tenth(end.size * base * multiple).clamp(1.0, 1000.0);
    }
    let left = length("marL", 0.0);
    let mut fields = Map::from_iter([
        ("textHorizontalAlign".to_string(), json!(align)),
        (
            "textLineHeightMultiple".to_string(),
            json!((multiple.clamp(0.5, 3.0) * 1000.0).round() / 1000.0),
        ),
        ("textMinimumLineHeight".to_string(), json!(height)),
        ("textMaximumLineHeight".to_string(), json!(height)),
        (
            "textParagraphSpacingBefore".to_string(),
            json!(if index == 0 { 0.0 } else { gap("spcBef") }),
        ),
        (
            "textParagraphSpacingAfter".to_string(),
            json!(gap("spcAft")),
        ),
        ("textLeftIndent".to_string(), json!(left)),
        ("textRightIndent".to_string(), json!(length("marR", 0.0))),
        (
            "textFirstLineIndent".to_string(),
            json!(length("indent", -1000.0).max(-left)),
        ),
        ("textListStyle".to_string(), json!("none")),
        ("textListLevel".to_string(), json!(level)),
    ]);
    if runs.iter().any(|(text, _)| text.contains('\t')) {
        let interval = attribute(&levels, "defTabSz")
            .and_then(real)
            .unwrap_or(914_400.0);
        fields.insert(
            "textDefaultTabInterval".into(),
            json!(tenth(interval * source.scale).clamp(1.0, 2000.0)),
        );
        let mut stops = levels
            .iter()
            .find_map(|node| child(*node, "tabLst"))
            .into_iter()
            .flat_map(|list| children(list, "tab"))
            .filter_map(|tab| {
                let position = tenth(number(Some(tab), "pos")? * source.scale);
                let alignment = match tab.attribute("algn") {
                    Some("r") => "right",
                    Some("ctr") => "center",
                    Some("dec") => "decimal",
                    _ => "left",
                };
                (0.0..=2000.0)
                    .contains(&position)
                    .then_some((position, alignment))
            })
            .collect::<Vec<_>>();
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        stops.dedup_by(|a, b| a.0 == b.0);
        let stops = stops
            .iter()
            .take(32)
            .map(|(position, alignment)| json!({"position": position, "alignment": alignment}))
            .collect::<Vec<_>>();
        if !stops.is_empty() {
            fields.insert("textTabStops".into(), json!(stops));
        }
    }
    let marker = if runs.iter().any(|(text, _)| !text.trim().is_empty()) {
        marker(&levels, level, counters, theme).unwrap_or_else(|message| {
            report.push(format!("slide {}: {message}", source.slide));
            Some(Marker {
                text: "\u{2022}".into(),
                list: None,
                color: None,
                size: 1.0,
            })
        })
    } else {
        None
    };
    Paragraph {
        fields,
        runs,
        marker,
        end,
    }
}

/// Writes the marker as text of the paragraph, in its own colour and size.
fn write_marker(paragraph: &mut Paragraph) {
    let Some(marker) = paragraph.marker.take() else {
        return;
    };
    let mut style = paragraph.runs[0].1.clone();
    style.size = tenth(style.size * marker.size);
    if let Some(color) = marker.color {
        style.fields.insert("textColor".into(), json!(color));
    }
    let number = |name: &str| paragraph.fields[name].as_f64().unwrap_or_default();
    let (left, hang) = (number("textLeftIndent"), number("textFirstLineIndent"));
    let aligned = paragraph.fields["textHorizontalAlign"] == "left" && hang < 0.0;
    if aligned {
        if !paragraph.fields.contains_key("textDefaultTabInterval") {
            paragraph
                .fields
                .insert("textDefaultTabInterval".into(), json!(100.0));
        }
        let stops = paragraph
            .fields
            .entry("textTabStops")
            .or_insert_with(|| json!([]));
        if let Some(stops) = stops.as_array_mut() {
            stops.retain(|stop| stop["position"].as_f64().is_some_and(|at| at > left));
            stops.insert(0, json!({"position": left, "alignment": "left"}));
            stops.truncate(32);
        }
    }
    let gap = if aligned { "\t" } else { " " };
    paragraph
        .runs
        .insert(0, (format!("{}{gap}", marker.text), style));
}

/// The text of a body, or `None` for one without paragraphs. A blank body gives empty text in the
/// style of its first paragraph.
pub fn convert(
    source: &Source,
    theme: &Theme,
    fitter: &Fitter,
    report: &mut Report,
) -> Option<TextContent> {
    let mut counters = Default::default();
    let mut paragraphs = children(source.body, "p")
        .enumerate()
        .map(|(index, node)| paragraph(node, index, source, theme, fitter, &mut counters, report))
        .collect::<Vec<_>>();
    if paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.runs)
        .all(|(text, _)| text.trim().is_empty())
    {
        paragraphs.truncate(1);
        let paragraph = paragraphs.first_mut()?;
        let style = paragraph.runs.first().map_or(&paragraph.end, |run| &run.1);
        paragraph.runs = vec![(String::new(), style.clone())];
    }
    // Orbit draws list markers in the style of the box, so others are written as text.
    let base = paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.runs)
        .map(|(_, style)| style.clone())
        .next()?;
    let look = |style: &Style| {
        let field = |name: &str| style.fields.get(name).cloned();
        (style.size, field("textColor"), field("fontFamily"))
    };
    let plain = paragraphs.iter().all(|paragraph| {
        paragraph.marker.as_ref().is_none_or(|marker| {
            let first = &paragraph.runs[0].1;
            marker.list.is_some()
                && marker.size == 1.0
                && look(first) == look(&base)
                && first.fields["bold"] == base.fields["bold"]
                && marker
                    .color
                    .as_ref()
                    .is_none_or(|color| Some(&json!(color)) == first.fields.get("textColor"))
        })
    });
    for paragraph in &mut paragraphs {
        match paragraph
            .marker
            .as_ref()
            .and_then(|marker| marker.list.clone())
        {
            Some(list) if plain => paragraph.fields.extend(list),
            _ => write_marker(paragraph),
        }
    }
    let mut merged: Vec<(String, Style)> = Vec::new();
    let mut append = |text: &str, style: &Style| match merged.last_mut() {
        Some((previous, last)) if last == style => previous.push_str(text),
        _ => merged.push((text.to_string(), style.clone())),
    };
    for (index, paragraph) in paragraphs.iter().enumerate() {
        for (text, style) in &paragraph.runs {
            append(text, style);
        }
        if index + 1 < paragraphs.len() {
            let last = paragraph.runs.last().map(|(_, style)| style);
            append("\n", last.unwrap_or(&paragraph.end));
        }
    }
    let text = merged.iter().map(|(text, _)| text.as_str()).collect();
    let first = merged[0].1.clone();
    let mut style = paragraphs[0].fields.clone();
    style.extend(first.fields.clone());
    style.insert("fontSize".into(), json!(first.size));
    style.insert("textVerticalAlign".into(), json!(source.frame.anchor));
    let overrides = paragraphs
        .iter()
        .map(|paragraph| {
            let mut fields = paragraph.fields.clone();
            fields.retain(|key, value| paragraphs[0].fields.get(key) != Some(value));
            for (key, neutral) in [("textTabStops", json!([])), ("textListStart", json!(1))] {
                let numbered = key != "textListStart" || fields.contains_key("textListPrefix");
                if numbered
                    && paragraphs[0].fields.contains_key(key)
                    && !paragraph.fields.contains_key(key)
                {
                    fields.insert(key.into(), neutral);
                }
            }
            // A number needs its whole format, because a bullet before it clears those fields.
            if paragraph.fields.contains_key("textListPrefix") {
                for key in [
                    "textListStyle",
                    "textListPrefix",
                    "textListPostfix",
                    "textListStart",
                ] {
                    fields.insert(key.into(), paragraph.fields[key].clone());
                }
            }
            fields
        })
        .collect::<Vec<_>>();
    if overrides.iter().any(|fields| !fields.is_empty()) {
        style.insert("textParagraphStyles".into(), json!(overrides));
    }
    let runs = (merged.len() > 1).then(|| {
        merged
            .iter()
            .map(|(text, style)| {
                let mut value = style.fields.clone();
                value.insert("fontSize".into(), json!(style.size));
                for (key, neutral) in [
                    ("capitalization", json!("None")),
                    ("strokeEnabled", json!(false)),
                    ("superscript", json!(0)),
                ] {
                    if first.fields.contains_key(key) && !value.contains_key(key) {
                        value.insert(key.into(), neutral);
                    }
                }
                json!({ "text": text, "style": value })
            })
            .collect()
    });
    Some(TextContent { text, runs, style })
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

    /// The installed family that shows `family`; renderers match its exact spelling.
    fn available(&self, family: &str) -> Option<&String> {
        self.embedded.get(&family.to_lowercase()).or_else(|| {
            self.families
                .iter()
                .find(|installed| installed.eq_ignore_ascii_case(family))
        })
    }

    fn fits(&mut self, layer: &Value, height: f64) -> bool {
        let mut style = layer["textStyle"].as_object().cloned().unwrap_or_default();
        style.insert("_fontScale".into(), json!(1.0));
        if let Some(runs) = layer.get("textRuns") {
            style.insert("_textRuns".into(), runs.clone());
        }
        // An empty box keeps room for one line.
        let text = layer["text"].as_str().filter(|text| !text.is_empty());
        self.renderer.text_fits_box(
            text.unwrap_or("X"),
            layer["bounds"]["width"].as_f64().unwrap_or_default() as usize,
            height as usize,
            style["fontSize"].as_f64().unwrap_or_default() as f32,
            &style,
        )
    }

    /// Uses the installed fonts, and shrinks text that a substitute font made too large.
    pub fn prepare(&self, layer: &mut Value, report: &mut Report) -> bool {
        let mut missing = Vec::new();
        for_each_style(layer, |style| {
            let Some(family) = style["fontFamily"].as_str() else {
                return;
            };
            match self.available(family) {
                Some(available) => style["fontFamily"] = json!(available),
                None => missing.push(family.to_string()),
            }
        });
        for family in &missing {
            report.push(format!(
                "font {family} is not installed on this computer; another font is used"
            ));
        }
        !missing.is_empty()
    }

    /// The least height that shows all text of `layer`, at least `height`.
    pub fn height(&mut self, layer: &Value, height: f64) -> f64 {
        if self.fits(layer, height) {
            return height;
        }
        let (mut low, mut high) = (height, 16384.0);
        while high - low > 1.0 {
            let middle = ((low + high) / 2.0).round();
            if self.fits(layer, middle) {
                high = middle;
            } else {
                low = middle;
            }
        }
        high
    }

    /// Width of the longest line without wrapping, with the margins.
    fn width(&mut self, layer: &Value) -> f64 {
        const ROOM: usize = 16384;
        let mut style = layer["textStyle"].as_object().cloned().unwrap_or_default();
        style.insert("_fontScale".into(), json!(1.0));
        style.insert("textHorizontalAlign".into(), json!("left"));
        if let Some(runs) = layer.get("textRuns") {
            style.insert("_textRuns".into(), runs.clone());
        }
        for paragraph in style
            .get_mut("textParagraphStyles")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            paragraph.remove("textHorizontalAlign");
        }
        let margin = |name: &str| style.get(name).and_then(Value::as_f64).unwrap_or(0.0);
        let margins = margin("textMarginLeft") + margin("textMarginRight");
        let size = margin("fontSize") as f32;
        let text = layer["text"].as_str().unwrap_or_default();
        let lines = self
            .renderer
            .text_line_mask_rects(text, ROOM, ROOM, size, &style);
        let right = lines.iter().map(|line| line.0 + line.2).max().unwrap_or(0);
        right as f64 + margins + 2.0
    }

    /// Writes the bounds of a text layer: `rect`, made larger where its text needs more room.
    pub fn fit(&mut self, layer: &mut Value, rect: &Rect, wrap: bool, report: &mut Report) {
        super::pptx_slide::shapes::place(layer, rect);
        let substituted = self.prepare(layer, report);
        let mut area = [0.0, 0.0, rect.w, rect.h];
        if !wrap {
            let extra = (self.width(layer) - rect.w).max(0.0);
            let before = match layer["textStyle"]["textHorizontalAlign"].as_str() {
                Some("center") => extra / 2.0,
                Some("right") => extra,
                _ => 0.0,
            };
            area = [-before, 0.0, rect.w + extra - before, rect.h];
            super::pptx_slide::shapes::place(layer, &rect.part(area));
        }
        let height = rect.h.round().max(1.0);
        if substituted {
            let smaller = (50..=100)
                .rev()
                .step_by(5)
                .map(|percent| scaled(layer, f64::from(percent) / 100.0))
                .find(|smaller| self.fits(smaller, height));
            if let Some(smaller) = smaller {
                *layer = smaller;
            }
        }
        // The aligned edge stays where it was.
        let extra = self.height(layer, height) - height;
        match layer["textStyle"]["textVerticalAlign"].as_str() {
            Some("middle") => {
                area[1] -= extra / 2.0;
                area[3] += extra / 2.0;
            }
            Some("bottom") => area[1] -= extra,
            _ => area[3] += extra,
        }
        super::pptx_slide::shapes::place(layer, &rect.part(area));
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
            if let Some(size) = style[key].as_f64().filter(|size| *size != 0.0) {
                style[key] = json!((size * factor * 10.0).round() / 10.0);
            }
        }
    });
    layer
}

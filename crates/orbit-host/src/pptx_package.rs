//! Reading of `.pptx` packages: ZIP parts, relationships, theme colours and the
//! import report shared by the slide converter.

use roxmltree::{Document, Node};
use std::{cell::Cell, collections::HashMap, fs::File, io::Read, path::Path};

const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;
const MAX_MEDIA_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const STRICT_REL_NS: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
pub const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub struct Relationship {
    pub kind: String,
    /// Part name inside the package, or the unchanged address of an external target.
    pub target: String,
    pub external: bool,
}

pub struct Package(zip::ZipArchive<File>);

impl Package {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path)
            .map_err(|error| format!("PowerPoint file could not be opened: {error}"))?;
        zip::ZipArchive::new(file)
            .map(Self)
            .map_err(|error| format!("PowerPoint file is not a valid .pptx package: {error}"))
    }

    pub fn bytes(&mut self, part: &str) -> Result<Vec<u8>, String> {
        let entry = self
            .0
            .by_name(part)
            .map_err(|error| format!("PowerPoint package part {part} is unavailable: {error}"))?;
        let mut bytes = Vec::new();
        entry
            .take(MAX_PART_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                format!("PowerPoint package part {part} could not be read: {error}")
            })?;
        if bytes.len() as u64 > MAX_PART_BYTES {
            return Err(format!("PowerPoint package part {part} is too large."));
        }
        Ok(bytes)
    }

    pub fn text(&mut self, part: &str) -> Result<String, String> {
        let text = String::from_utf8(self.bytes(part)?)
            .map_err(|_| format!("PowerPoint package part {part} is not UTF-8 XML."))?;
        // "Strict Open XML" files use the same vocabulary with other namespace addresses.
        Ok(text.replace(STRICT_REL_NS, REL_NS))
    }

    /// Copies a media part of any usual length to `target` without holding it in memory.
    pub fn copy(&mut self, part: &str, target: &Path) -> Result<(), String> {
        let entry = self
            .0
            .by_name(part)
            .map_err(|error| format!("PowerPoint package part {part} is unavailable: {error}"))?;
        let mut file = File::create(target).map_err(|error| error.to_string())?;
        let copied = std::io::copy(&mut entry.take(MAX_MEDIA_BYTES + 1), &mut file)
            .map_err(|error| error.to_string())?;
        if copied > MAX_MEDIA_BYTES {
            return Err("it is larger than 4 GiB".into());
        }
        Ok(())
    }

    /// A part without a relationships file has no relationships.
    pub fn relationships(&mut self, part: &str) -> Result<HashMap<String, Relationship>, String> {
        let (directory, name) = part.rsplit_once('/').unwrap_or(("", part));
        let rels = format!("{directory}/_rels/{name}.rels");
        if self.0.index_for_name(&rels).is_none() {
            return Ok(HashMap::new());
        }
        let text = self.text(&rels)?;
        let document = parse(&text)?;
        Ok(document
            .root_element()
            .children()
            .filter(Node::is_element)
            .filter_map(|node| {
                let target = node.attribute("Target")?;
                let external = node.attribute("TargetMode") == Some("External");
                Some((
                    node.attribute("Id")?.to_string(),
                    Relationship {
                        kind: node.attribute("Type")?.to_string(),
                        target: if external {
                            target.to_string()
                        } else {
                            resolve(part, target)
                        },
                        external,
                    },
                ))
            })
            .collect())
    }
}

fn resolve(base: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        let mut parts: Vec<&str> = base.split('/').collect();
        parts.pop();
        parts
    };
    for segment in target.split('/') {
        match segment {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            segment => parts.push(segment),
        }
    }
    parts.join("/")
}

pub fn parse(text: &str) -> Result<Document<'_>, String> {
    Document::parse(text).map_err(|error| format!("PowerPoint XML is invalid: {error}"))
}

pub fn related<'a>(
    relationships: &'a HashMap<String, Relationship>,
    suffix: &str,
) -> Option<&'a str> {
    relationships
        .values()
        .find(|relationship| relationship.kind.ends_with(suffix))
        .map(|relationship| relationship.target.as_str())
}

pub fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == name)
}

pub fn children<'a, 'i>(
    node: Node<'a, 'i>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |child| child.is_element() && child.tag_name().name() == name)
}

/// Import report: duplicates collapse so deck-wide losses are listed once.
#[derive(Default)]
pub struct Report(pub Vec<String>);

impl Report {
    pub fn push(&mut self, message: String) {
        if !self.0.contains(&message) {
            self.0.push(message);
        }
    }
}

/// A percentage: thousandths of a percent, or the literal percentage of strict files.
/// Numbers beyond this come from a damaged file.
const LARGEST: f64 = 1e15;

pub fn real(value: &str) -> Option<f64> {
    let number = value.parse::<f64>().ok()?;
    (number.abs() <= LARGEST).then_some(number)
}

pub fn fraction(value: &str) -> Option<f64> {
    match value.strip_suffix('%') {
        Some(percent) => real(percent).map(|value| value / 100.0),
        None => real(value).map(|value| value / 100_000.0),
    }
}

pub struct Theme<'a> {
    colors: HashMap<String, String>,
    color_map: HashMap<String, String>,
    major: String,
    minor: String,
    /// The fill, line and effect styles that shapes refer to by number.
    format: Option<Node<'a, 'a>>,
    /// A colour used a transform that is not applied.
    pub unsupported: Cell<bool>,
}

impl<'a> Theme<'a> {
    /// `documents` are the slide, its layout and its master. The nearest colour map applies.
    pub fn new(theme: &'a Document<'a>, documents: [&Document; 3]) -> Self {
        let elements = theme
            .descendants()
            .find(|node| node.tag_name().name() == "themeElements");
        let colors = elements
            .and_then(|node| child(node, "clrScheme"))
            .into_iter()
            .flat_map(|scheme| scheme.children().filter(Node::is_element))
            .filter_map(|node| {
                let color = node.children().find(Node::is_element)?;
                Some((node.tag_name().name().to_string(), literal(color)?))
            })
            .collect();
        let font = |name: &str| {
            elements
                .and_then(|node| child(node, "fontScheme"))
                .and_then(|scheme| child(scheme, name))
                .and_then(|font| child(font, "latin"))
                .and_then(|latin| latin.attribute("typeface"))
                .unwrap_or_default()
                .to_string()
        };
        let color_map = documents
            .iter()
            .find_map(|document| {
                document
                    .descendants()
                    .find(|node| matches!(node.tag_name().name(), "clrMap" | "overrideClrMapping"))
            })
            .into_iter()
            .flat_map(|map| map.attributes())
            .map(|attribute| (attribute.name().to_string(), attribute.value().to_string()))
            .collect();
        Self {
            colors,
            color_map,
            major: font("majorFont"),
            minor: font("minorFont"),
            format: elements.and_then(|node| child(node, "fmtScheme")),
            unsupported: Cell::new(false),
        }
    }

    /// Entry `index`, counted from 1, of a style list such as `fillStyleLst`.
    pub fn style(&self, list: &str, index: usize) -> Option<Node<'a, 'a>> {
        child(self.format?, list)?
            .children()
            .filter(Node::is_element)
            .nth(index.checked_sub(1)?)
    }

    /// Fill `index` of the theme; the background fills count from 1001.
    pub fn fill(&self, index: usize) -> Option<Node<'a, 'a>> {
        if index > 1000 {
            self.style("bgFillStyleLst", index - 1000)
        } else {
            self.style("fillStyleLst", index)
        }
    }

    /// A colour of the theme by its role, such as `tx1` or `hlink`.
    pub fn named(&self, role: &str) -> Option<String> {
        let key = self.color_map.get(role).map_or(role, String::as_str);
        self.colors.get(key).cloned()
    }

    /// Resolves the colour child of a fill-like element (`a:solidFill`, `p:bgRef`). `placeholder`
    /// is the colour a theme style takes from the shape that refers to it.
    pub fn color(&self, fill: Node, placeholder: Option<&str>) -> Option<String> {
        let color = fill
            .children()
            .find(|node| node.is_element() && node.tag_name().name().ends_with("Clr"))?;
        self.direct_color(color, placeholder)
    }

    /// Resolves a colour element itself, such as `a:srgbClr`.
    pub fn direct_color(&self, color: Node, placeholder: Option<&str>) -> Option<String> {
        let base = match color.tag_name().name() {
            "schemeClr" => match color.attribute("val")? {
                "phClr" => placeholder?.to_string(),
                role => self.named(role)?,
            },
            _ => literal(color)?,
        };
        if !color.children().any(|node| node.is_element()) {
            return Some(base);
        }
        let [blue, green, red, alpha] = crate::native_compositor::parse_color(&base)?;
        let mut rgb = [red, green, blue].map(|channel| f64::from(channel) / 255.0);
        let mut alpha = f64::from(alpha) / 255.0;
        for change in color.children().filter(Node::is_element) {
            let name = change.tag_name().name();
            let value = change.attribute("val");
            let amount = if name.starts_with("hue") && name != "hueMod" {
                value.and_then(real).map(|value| value / 21_600_000.0)
            } else {
                value.and_then(fraction)
            };
            match (name, amount) {
                ("alpha", Some(amount)) => alpha = amount,
                ("alphaMod", Some(amount)) => alpha *= amount,
                ("alphaOff", Some(amount)) => alpha += amount,
                ("inv", _) => rgb = rgb.map(|value| 1.0 - value),
                ("gray", _) => rgb = [0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]; 3],
                // Gamma and its inverse cancel out around the tint or shade between them.
                ("gamma" | "invGamma", _) => {}
                (name, amount) => match amount.and_then(|amount| transform(rgb, name, amount)) {
                    Some(changed) => rgb = changed,
                    None => self.unsupported.set(true),
                },
            }
        }
        Some(hex(rgb, alpha))
    }

    pub fn font(&self, typeface: &str) -> String {
        match typeface {
            "+mj-lt" => self.major.clone(),
            "+mn-lt" => self.minor.clone(),
            other => other.to_string(),
        }
    }

    pub fn paragraph_font(&self, index: &str) -> Option<String> {
        match index {
            "major" => Some(self.major.clone()),
            "minor" => Some(self.minor.clone()),
            _ => None,
        }
        .filter(|family| !family.is_empty())
    }
}

/// `#RRGGBB`, with an alpha pair only for a colour that is not opaque.
fn hex(rgb: [f64; 3], alpha: f64) -> String {
    let byte = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    let [red, green, blue] = rgb.map(byte);
    match byte(alpha) {
        255 => format!("#{red:02X}{green:02X}{blue:02X}"),
        alpha => format!("#{red:02X}{green:02X}{blue:02X}{alpha:02X}"),
    }
}

/// Mixes a colour with black (negative `amount`) or white, as the shaded faces of a shape do.
pub fn shaded(color: &str, amount: f64) -> String {
    let Some([blue, green, red, alpha]) = crate::native_compositor::parse_color(color) else {
        return color.to_string();
    };
    let target = if amount < 0.0 { 0.0 } else { 1.0 };
    let rgb = [red, green, blue].map(|channel| {
        let value = f64::from(channel) / 255.0;
        value + (target - value) * amount.abs()
    });
    hex(rgb, f64::from(alpha) / 255.0)
}

/// The value of a colour element that does not depend on the theme.
fn literal(color: Node) -> Option<String> {
    let part = |name: &str| color.attribute(name).and_then(fraction);
    Some(match color.tag_name().name() {
        "srgbClr" => format!("#{}", color.attribute("val")?),
        "sysClr" => match (color.attribute("lastClr"), color.attribute("val")) {
            (Some(last), _) => format!("#{last}"),
            (None, Some("window" | "menu" | "highlightText" | "infoBk")) => "#FFFFFF".into(),
            (None, _) => "#000000".into(),
        },
        "scrgbClr" => hex([part("r")?, part("g")?, part("b")?].map(encoded), 1.0),
        "hslClr" => {
            let hue = real(color.attribute("hue")?)? / 21_600_000.0;
            hex(from_hsl(hue, part("sat")?, part("lum")?), 1.0)
        }
        "prstClr" => {
            let value = match color.attribute("val")? {
                "black" => "000000",
                "white" => "FFFFFF",
                "red" => "FF0000",
                "green" => "008000",
                "lime" => "00FF00",
                "blue" => "0000FF",
                "navy" => "000080",
                "yellow" => "FFFF00",
                "orange" => "FFA500",
                "gold" => "FFD700",
                "purple" => "800080",
                "magenta" | "fuchsia" => "FF00FF",
                "cyan" | "aqua" => "00FFFF",
                "teal" => "008080",
                "maroon" => "800000",
                "olive" => "808000",
                "brown" => "A52A2A",
                "pink" => "FFC0CB",
                "gray" | "grey" => "808080",
                "silver" => "C0C0C0",
                "ltGray" | "lightGray" | "lightGrey" | "ltGrey" => "D3D3D3",
                "dkGray" | "darkGray" | "darkGrey" | "dkGrey" => "A9A9A9",
                "dkBlue" | "darkBlue" => "00008B",
                "dkGreen" | "darkGreen" => "006400",
                "dkRed" | "darkRed" => "8B0000",
                "ltBlue" | "lightBlue" => "ADD8E6",
                "ltGreen" | "lightGreen" => "90EE90",
                _ => return None,
            };
            format!("#{value}")
        }
        _ => return None,
    })
}

fn encoded(value: f64) -> f64 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// Hue as a fraction of a full turn.
fn from_hsl(hue: f64, saturation: f64, light: f64) -> [f64; 3] {
    let chroma = (1.0 - (2.0 * light - 1.0).abs()) * saturation.clamp(0.0, 1.0);
    [0.0, 8.0, 4.0].map(|offset| {
        let k = (offset + hue.rem_euclid(1.0) * 12.0) % 12.0;
        light - chroma / 2.0 * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}

/// One DrawingML colour transform. PowerPoint applies tint and shade to linear light, and the
/// luminance and saturation transforms to HSL.
fn transform(rgb: [f64; 3], name: &str, amount: f64) -> Option<[f64; 3]> {
    let linear = |value: f64| {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    match name {
        "shade" => return Some(rgb.map(|value| encoded(linear(value) * amount))),
        "tint" => return Some(rgb.map(|value| encoded(1.0 - (1.0 - linear(value)) * amount))),
        _ => {}
    }
    let high = rgb.into_iter().fold(0.0, f64::max);
    let low = rgb.into_iter().fold(1.0, f64::min);
    let (light, chroma) = ((high + low) / 2.0, high - low);
    let range = |light: f64| 1.0 - (2.0 * light - 1.0).abs();
    let saturation = if chroma == 0.0 {
        0.0
    } else {
        chroma / range(light)
    };
    if name.starts_with("hue") {
        let [red, green, blue] = rgb;
        let hue = if chroma == 0.0 {
            0.0
        } else if high == red {
            (green - blue) / chroma / 6.0
        } else if high == green {
            (blue - red) / chroma / 6.0 + 1.0 / 3.0
        } else {
            (red - green) / chroma / 6.0 + 2.0 / 3.0
        };
        let hue = match name {
            "hue" => amount,
            "hueOff" => hue + amount,
            _ => hue.rem_euclid(1.0) * amount,
        };
        return Some(from_hsl(hue, saturation, light));
    }
    let (new_light, new_saturation) = match name {
        "lum" => (amount, saturation),
        "lumMod" => (light * amount, saturation),
        "lumOff" => (light + amount, saturation),
        "sat" => (light, amount),
        "satMod" => (light, saturation * amount),
        "satOff" => (light, saturation + amount),
        _ => return None,
    };
    let new_light = new_light.clamp(0.0, 1.0);
    // The hue stays, so every channel keeps its relative distance to the lightness.
    let stretch = if chroma == 0.0 {
        0.0
    } else {
        new_saturation.clamp(0.0, 1.0) * range(new_light) / chroma
    };
    Some(rgb.map(|value| (new_light + (value - light) * stretch).clamp(0.0, 1.0)))
}

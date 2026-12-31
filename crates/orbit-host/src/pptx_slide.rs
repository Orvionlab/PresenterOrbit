//! One `.pptx` slide to an Orbit slide: the background and the shapes of master, layout and slide
//! in z-order, with everything a placeholder inherits. What Orbit cannot show is reported.

use super::pptx_package::{
    child, parse, real, related, shaded, Package, Relationship, Report, Theme, REL_NS,
};
use super::pptx_text::{self, Fallback, Frame, Source};
#[path = "pptx_builds.rs"]
mod builds;
#[path = "pptx_chart.rs"]
mod chart;
#[path = "pptx_metafile.rs"]
mod metafile;
#[path = "pptx_paint.rs"]
pub(super) mod paint;
#[path = "pptx_shapes.rs"]
pub(super) mod shapes;
#[path = "pptx_table.rs"]
mod table;
#[path = "pptx_transition.rs"]
mod transition;
use image::{DynamicImage, RgbaImage};
use paint::Paint;
use roxmltree::{Document, Node};
use serde_json::{json, Map, Value};
use shapes::{Look, Stroke};
use std::{
    collections::HashMap,
    fs,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

const IMAGE_EXTENSIONS: [&str; 9] = [
    "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "webp", "svg",
];
const EMU_PER_INCH: f64 = 914_400.0;

type Relationships = Rc<HashMap<String, Relationship>>;

/// Maps slide EMU to workspace pixels with one scale. The slide keeps its own proportions
/// and fits inside the requested size.
pub struct Deck {
    width: f64,
    height: f64,
    pub scale: f64,
    /// `presentation.xml`, for the default text style.
    pub presentation: String,
    /// `tableStyles.xml`, if the deck has one.
    pub table_styles: Option<String>,
    /// Whether the slide show uses the times after which slides advance.
    pub timings: bool,
}

impl Deck {
    pub fn new(width: f64, height: f64, size: (u32, u32)) -> Self {
        let scale = (f64::from(size.0) / width).min(f64::from(size.1) / height);
        Self {
            width: (width * scale).round().max(1.0),
            height: (height * scale).round().max(1.0),
            scale,
            presentation: String::new(),
            table_styles: None,
            timings: true,
        }
    }
}

pub struct Media {
    pub root: PathBuf,
    extracted: HashMap<String, PathBuf>,
    text: pptx_text::Fitter,
}

impl Media {
    pub fn new(root: PathBuf, fonts: HashMap<String, String>) -> Self {
        Self {
            root,
            extracted: HashMap::new(),
            text: pptx_text::Fitter::new(fonts),
        }
    }

    /// Copies an image part into the import. `key` names what `change` does to its pixels.
    fn extract(
        &mut self,
        package: &mut Package,
        part: &str,
        key: &str,
        change: Option<&dyn Fn(DynamicImage) -> Result<DynamicImage, String>>,
    ) -> Result<PathBuf, String> {
        let key = format!("{part} {key}");
        if let Some(path) = self.extracted.get(&key) {
            return Ok(path.clone());
        }
        let extension = Path::new(part)
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let name = self.extracted.len();
        let mut target;
        if matches!(extension.as_str(), "emf" | "wmf") {
            target = self.root.join(format!("{name}.png"));
            metafile::render(&package.bytes(part)?)?
                .save(&target)
                .map_err(|error| error.to_string())?;
        } else if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
            target = self.root.join(format!("{name}.{extension}"));
            fs::write(&target, package.bytes(part)?).map_err(|error| error.to_string())?;
        } else {
            return Err(format!("unsupported image format {part}"));
        }
        if let Err(error) = crate::portable_bundle::validate_asset(&target) {
            fs::remove_file(&target).map_err(|error| error.to_string())?;
            return Err(error);
        }
        if let Some(change) = change {
            let image = crate::native_render::decode_image(&target);
            fs::remove_file(&target).map_err(|error| error.to_string())?;
            let image = change(DynamicImage::clone(&image?))?;
            target.set_extension("png");
            image.save(&target).map_err(|error| error.to_string())?;
        }
        self.extracted.insert(key, target.clone());
        Ok(target)
    }

    /// Stores a picture made during the import.
    fn store(&mut self, key: String, extension: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        if let Some(path) = self.extracted.get(&key) {
            return Ok(path.clone());
        }
        let target = self
            .root
            .join(format!("{}.{extension}", self.extracted.len()));
        fs::write(&target, bytes).map_err(|error| error.to_string())?;
        crate::portable_bundle::validate_asset(&target)?;
        self.extracted.insert(key, target.clone());
        Ok(target)
    }

    /// Copies a video or audio part, converted when Orbit does not play its format.
    fn recording(
        &mut self,
        package: &mut Package,
        part: &str,
        kind: &str,
    ) -> Result<PathBuf, String> {
        if let Some(path) = self.extracted.get(part) {
            return Ok(path.clone());
        }
        let folder = self.root.join(self.extracted.len().to_string());
        fs::create_dir(&folder).map_err(|error| error.to_string())?;
        let name = part.rsplit('/').next().unwrap_or(part);
        let copy = folder.join(name);
        let target = package.copy(part, &copy).and_then(|()| {
            if crate::portable_bundle::bundle_asset_kind(&copy) == Some(kind) {
                crate::portable_bundle::validate_asset(&copy)?;
                return Ok(copy.clone());
            }
            let target = folder.join(if kind == "video" {
                "video.mp4"
            } else {
                "audio.wav"
            });
            super::presentation_files::transcode(&copy, &target)?;
            fs::remove_file(&copy).map_err(|error| error.to_string())?;
            crate::portable_bundle::validate_asset(&target)?;
            Ok(target)
        });
        if target.is_err() {
            fs::remove_dir_all(&folder).map_err(|error| error.to_string())?;
        }
        let target = target?;
        self.extracted.insert(part.to_string(), target.clone());
        Ok(target)
    }
}

fn source_fields(path: &Path, kind: &str) -> Map<String, Value> {
    let url = url::Url::from_file_path(path)
        .map(String::from)
        .unwrap_or_default();
    Map::from_iter([
        ("fill".to_string(), json!("Media")),
        ("fillType".to_string(), json!("media")),
        ("fillEnabled".to_string(), json!(true)),
        ("mediaType".to_string(), json!(kind)),
        ("mediaScale".to_string(), json!("Stretch to Fill")),
        ("mediaUrl".to_string(), json!(url)),
        ("sourceUrl".to_string(), json!(url)),
        ("mediaSourcePath".to_string(), json!(path)),
        ("sourcePath".to_string(), json!(path)),
    ])
}

/// Left, top, right and bottom insets as fractions of a picture; negative values extend it.
type Edges = [f64; 4];

fn edges(node: Option<Node>) -> Option<Edges> {
    let edges = ["l", "t", "r", "b"].map(|name| number(node, name).unwrap_or(0.0) / 100_000.0);
    edges.iter().any(|edge| *edge != 0.0).then_some(edges)
}

/// Keeps the area inside `edges`; area outside the picture becomes transparent.
fn cut(image: &DynamicImage, [left, top, right, bottom]: Edges) -> Result<DynamicImage, String> {
    let (width, height) = (f64::from(image.width()), f64::from(image.height()));
    let (x, y) = ((left * width).round(), (top * height).round());
    let w = (width * (1.0 - right)).round() - x;
    let h = (height * (1.0 - bottom)).round() - y;
    if !(1.0..=16384.0).contains(&w) || !(1.0..=16384.0).contains(&h) {
        return Err("its crop is invalid".into());
    }
    if x >= 0.0 && y >= 0.0 && x + w <= width && y + h <= height {
        return Ok(image.crop_imm(x as u32, y as u32, w as u32, h as u32));
    }
    let mut canvas = DynamicImage::new_rgba8(w as u32, h as u32);
    image::imageops::replace(&mut canvas, &image.to_rgba8(), -x as i64, -y as i64);
    Ok(canvas)
}

/// A box on the slide in pixels. The rotation is clockwise around its centre, after the flips.
#[derive(Clone, Copy)]
pub struct Rect {
    x: f64,
    y: f64,
    pub w: f64,
    pub h: f64,
    pub rotation: f64,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Rect {
    pub fn bounds(&self) -> Value {
        let (x, y) = (self.x.round(), self.y.round());
        if self.rotation == 0.0 {
            // Rounded edges keep neighbours touching.
            return json!({
                "x": x, "y": y,
                "width": ((self.x + self.w).round() - x).max(1.0),
                "height": ((self.y + self.h).round() - y).max(1.0),
            });
        }
        let (w, h) = (self.w.round().max(1.0), self.h.round().max(1.0));
        json!({
            "x": (self.x + (self.w - w) / 2.0).round(), "y": (self.y + (self.h - h) / 2.0).round(),
            "width": w, "height": h,
        })
    }

    /// The box at `[left, top, right, bottom]` inside this one, moved, turned and flipped along.
    pub fn part(&self, [left, top, right, bottom]: [f64; 4]) -> Self {
        let mut dx = (left + right - self.w) / 2.0;
        let mut dy = (top + bottom - self.h) / 2.0;
        if self.flip_h {
            dx = -dx;
        }
        if self.flip_v {
            dy = -dy;
        }
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (w, h) = (right - left, bottom - top);
        Self {
            x: self.x + self.w / 2.0 + dx * cos - dy * sin - w / 2.0,
            y: self.y + self.h / 2.0 + dx * sin + dy * cos - h / 2.0,
            w,
            h,
            ..*self
        }
    }

    /// The box for text inside this one: text is never mirrored, but turns over with its shape.
    fn text(&self, area: [f64; 4], turn: f64) -> Self {
        let mut rect = self.part(area);
        rect.rotation += turn + if rect.flip_v { 180.0 } else { 0.0 };
        (rect.flip_h, rect.flip_v) = (false, false);
        if turn.abs() == 90.0 {
            rect.x += (rect.w - rect.h) / 2.0;
            rect.y += (rect.h - rect.w) / 2.0;
            std::mem::swap(&mut rect.w, &mut rect.h);
        }
        rect.rotation = rect.rotation.rem_euclid(360.0);
        rect
    }
}

/// Places the coordinates of a slide or group on the slide.
#[derive(Clone, Copy)]
struct Space {
    /// The area that the coordinates `0,0` to `1,1` cover, before `frame` turns it.
    scale: (f64, f64),
    origin: (f64, f64),
    /// The group itself, whose centre its content turns around.
    frame: Rect,
}

impl Space {
    fn slide(scale: f64) -> Self {
        Self {
            scale: (scale, scale),
            origin: (0.0, 0.0),
            frame: Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
                rotation: 0.0,
                flip_h: false,
                flip_v: false,
            },
        }
    }

    fn place(&self, xfrm: Node) -> Option<Rect> {
        let (offset, extent) = (child(xfrm, "off"), child(xfrm, "ext"));
        let (x, y) = (number(offset, "x")?, number(offset, "y")?);
        let (w, h) = (number(extent, "cx")?, number(extent, "cy")?);
        let turn = number(Some(xfrm), "rot").unwrap_or(0.0) / 60_000.0;
        // A shape on its side is stretched by the scale of the other axis.
        let on_side = (45.0..135.0).contains(&turn.rem_euclid(180.0));
        let (sx, sy) = if on_side {
            (self.scale.1, self.scale.0)
        } else {
            self.scale
        };
        let center = (
            (x + w / 2.0) * self.scale.0 + self.origin.0,
            (y + h / 2.0) * self.scale.1 + self.origin.1,
        );
        let (w, h) = (w * sx, h * sy);
        let flag = |name: &str| matches!(xfrm.attribute(name), Some("1" | "true"));
        // The space of a group is seen from its own top left corner.
        // Far more than any slide shows; a damaged file must not ask for a picture of that size.
        let within = |value: f64| value.clamp(-FARTHEST, FARTHEST);
        let center = (within(center.0), within(center.1));
        let (w, h) = (w.abs().min(FARTHEST), h.abs().min(FARTHEST));
        let area = [
            center.0 - w / 2.0,
            center.1 - h / 2.0,
            center.0 + w / 2.0,
            center.1 + h / 2.0,
        ];
        let mut rect = self.frame.part(area);
        let mirrored = self.frame.flip_h != self.frame.flip_v;
        rect.rotation =
            (self.frame.rotation + if mirrored { -turn } else { turn }).rem_euclid(360.0);
        rect.flip_h = self.frame.flip_h != flag("flipH");
        rect.flip_v = self.frame.flip_v != flag("flipV");
        Some(rect)
    }
}

/// Largest position and size of an object in pixels.
pub(super) const FARTHEST: f64 = 32_768.0;

pub(super) fn number(node: Option<Node>, name: &str) -> Option<f64> {
    real(node?.attribute(name)?)
}

#[derive(Clone)]
struct Placeholder {
    kind: String,
    index: Option<String>,
}

pub(super) fn is(node: &Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}

fn placeholder(shape: Node) -> Option<Placeholder> {
    let properties = shape
        .children()
        .find(|node| node.is_element() && node.tag_name().name().starts_with("nv"))?;
    let ph = child(child(properties, "nvPr")?, "ph")?;
    let kind = match ph.attribute("type") {
        None | Some("obj" | "subTitle") => "body",
        Some("ctrTitle") => "title",
        Some(other) => other,
    };
    Some(Placeholder {
        kind: kind.to_string(),
        index: ph.attribute("idx").map(str::to_string),
    })
}

fn find_placeholder<'a>(document: &'a Document<'a>, wanted: &Placeholder) -> Option<Node<'a, 'a>> {
    let shapes = || {
        document
            .descendants()
            .filter(|node| is(node, "sp"))
            .filter_map(|node| Some((node, placeholder(node)?)))
    };
    shapes()
        .find(|(_, found)| wanted.index.is_some() && found.index == wanted.index)
        .or_else(|| shapes().find(|(_, found)| found.kind == wanted.kind))
        .map(|(node, _)| node)
}

fn shape_name(shape: Node) -> String {
    shape
        .descendants()
        .find(|node| is(node, "cNvPr"))
        .and_then(|node| node.attribute("name"))
        .unwrap_or("unnamed")
        .to_string()
}

/// The name of text layers that the editor titles by their text.
pub(super) const DEFAULT_TEXT_NAME: &str = "Text Box";

/// The name that the author gave a shape, or the default name for one that PowerPoint named itself.
fn text_name(shape: Node) -> String {
    let name = shape_name(shape);
    let id = shape
        .descendants()
        .find(|node| is(node, "cNvPr"))
        .and_then(|node| node.attribute("id"))
        .and_then(|id| id.parse::<u32>().ok());
    let automatic = name.rsplit_once(' ').is_some_and(|(label, number)| {
        // PowerPoint numbers a new shape one below its id, in every language. A pasted shape can get another id.
        number.parse::<u32>().is_ok_and(|number| {
            number.checked_add(1) == id
                || matches!(
                    label,
                    "TextBox"
                        | "Text Box"
                        | "Title"
                        | "Subtitle"
                        | "Text Placeholder"
                        | "Content Placeholder"
                        | "PlaceHolder"
                        | "Rectangle"
                        | "Tekstvak"
                        | "Titel"
                        | "Ondertitel"
                        | "Tijdelijke aanduiding voor tekst"
                        | "Tijdelijke aanduiding voor inhoud"
                        | "Rechthoek"
                )
        })
    });
    if automatic || name == "unnamed" || name.is_empty() || name.starts_with("Google Shape;") {
        return DEFAULT_TEXT_NAME.to_string();
    }
    name
}

/// Shapes that a slide does not fill in are only outlines in the editor.
fn is_placeholder(node: Node) -> bool {
    placeholder(node).is_some()
}

/// The slide, layout, master and theme that a property can come from.
#[derive(Clone, Copy)]
enum Origin {
    Own,
    Layout,
    Master,
    Theme,
}

/// What a group gives to its content.
#[derive(Clone, Copy)]
struct Context<'n> {
    space: Space,
    fill: Option<(Node<'n, 'n>, Origin)>,
}

/// A shape or picture with the placeholders it inherits from, nearest first.
struct Chain<'n>(Vec<(Node<'n, 'n>, Origin)>);

impl<'n> Chain<'n> {
    fn properties(&self) -> impl Iterator<Item = (Node<'n, 'n>, Origin)> + '_ {
        self.0
            .iter()
            .filter_map(|(node, origin)| Some((child(*node, "spPr")?, *origin)))
    }

    fn geometry(&self) -> Option<Node<'n, 'n>> {
        self.properties().map(|(node, _)| node).find(|node| {
            child(*node, "prstGeom")
                .or(child(*node, "custGeom"))
                .is_some()
        })
    }

    fn style(&self, name: &str) -> Option<Node<'n, 'n>> {
        self.0
            .iter()
            .find_map(|(node, _)| child(child(*node, "style")?, name))
    }
}

struct Walker<'p, 'a> {
    package: &'p mut Package,
    media: &'p mut Media,
    report: &'p mut Report,
    theme: &'p Theme<'p>,
    /// Of the part that is walked, the layout, the master and the theme.
    relationships: [Relationships; 4],
    deck: &'p Deck,
    layout: &'a Document<'a>,
    master: &'a Document<'a>,
    presentation: &'a Document<'a>,
    number: usize,
    layers: Vec<Value>,
    actions: Vec<Value>,
    /// The layers made from each shape ID; those of a group cover its whole content.
    owners: HashMap<String, Range<usize>>,
}

impl<'a> Walker<'_, 'a> {
    fn lose(&mut self, message: String) {
        let at = self.number;
        self.report.push(format!("slide {at}: {message}"));
    }

    /// `decoration` walks a layout or master, whose placeholders only serve slides.
    fn walk<'n>(&mut self, parent: Node<'n, 'n>, context: Context<'n>, decoration: bool)
    where
        'a: 'n,
    {
        for node in parent.children().filter(Node::is_element) {
            let node = if is(&node, "AlternateContent") {
                match self.alternative(node) {
                    Some(content) => {
                        self.walk(content, context, decoration);
                        continue;
                    }
                    None => continue,
                }
            } else {
                node
            };
            if decoration && is_placeholder(node) {
                continue;
            }
            let first = self.layers.len();
            match node.tag_name().name() {
                "sp" | "cxnSp" => self.shape(node, context),
                "pic" => self.picture(node, context),
                "grpSp" => self.group(node, context, decoration),
                "graphicFrame" => {
                    self.frame(node, context);
                    self.build_together(first);
                }
                "nvGrpSpPr" | "grpSpPr" | "extLst" => {}
                other => self.lose(format!("{other} content is not imported")),
            }
            let id = node
                .descendants()
                .find(|node| is(node, "cNvPr"))
                .and_then(|node| node.attribute("id"));
            if let Some(id) = id {
                self.owners.insert(id.to_string(), first..self.layers.len());
            }
        }
    }

    /// The version of new content that older programs show, such as the picture of a formula.
    fn alternative<'n>(&mut self, node: Node<'n, 'n>) -> Option<Node<'n, 'n>> {
        let content = |name| {
            child(node, name).filter(|content| content.children().any(|node| node.is_element()))
        };
        let new_chart = child(node, "Choice")
            .is_some_and(|choice| choice.descendants().any(|node| is(&node, "graphicFrame")))
            && content("Fallback")
                .is_some_and(|old| !old.descendants().any(|node| is(&node, "pic")));
        if new_chart {
            self.lose("a chart of a type that Orbit cannot draw is not imported".into());
            return None;
        }
        content("Fallback").or_else(|| content("Choice"))
    }

    fn chain<'n>(&self, shape: Node<'n, 'n>, found: Option<&Placeholder>) -> Chain<'n>
    where
        'a: 'n,
    {
        let mut chain = vec![(shape, Origin::Own)];
        if let Some(found) = found {
            let layout = find_placeholder(self.layout, found);
            let wanted = layout
                .and_then(placeholder)
                .unwrap_or_else(|| found.clone());
            chain.extend(layout.map(|node| (node, Origin::Layout)));
            chain.extend(find_placeholder(self.master, &wanted).map(|node| (node, Origin::Master)));
        }
        Chain(chain)
    }

    fn place(&self, chain: &Chain, context: Context) -> Option<Rect> {
        chain
            .properties()
            .find_map(|(node, _)| context.space.place(child(node, "xfrm")?))
    }

    /// Lets the layers from `first` appear and disappear as one object.
    fn build_together(&mut self, first: usize) {
        if let [layer, _, ..] = &self.layers[first..] {
            let group = layer["id"].clone();
            for layer in &mut self.layers[first..] {
                layer["buildGroup"] = group.clone();
            }
        }
    }

    fn push(&mut self, mut layer: Value) {
        layer["id"] = json!(format!("layer-{}", self.layers.len() + 1));
        self.layers.push(layer);
    }

    /// Resolves a fill for `rect`. `ph` is the colour that a theme style leaves open.
    fn paint(
        &mut self,
        fill: Node,
        origin: Origin,
        ph: Option<&str>,
        rect: &Rect,
        owner: &str,
    ) -> Paint {
        let theme = self.theme;
        let size = (
            rect.w.round().clamp(1.0, 4096.0) as u32,
            rect.h.round().clamp(1.0, 4096.0) as u32,
        );
        let image = match fill.tag_name().name() {
            "solidFill" => {
                let color = theme.color(fill, ph);
                if color.is_none() {
                    self.lose(format!("the fill colour of {owner} is unknown"));
                }
                return color.map_or(Paint::None, Paint::Color);
            }
            "gradFill" => {
                let stops = paint::stops(fill, theme, ph);
                if stops.is_empty() {
                    self.lose(format!("the gradient of {owner} has no colours"));
                    return Paint::None;
                }
                if child(fill, "path").is_none() {
                    return Paint::Fields(paint::linear(fill, &stops));
                }
                paint::radial(fill, &stops, size)
            }
            "pattFill" => {
                let dot = EMU_PER_INCH / 96.0 * self.deck.scale;
                let (image, known) = paint::patterned(fill, theme, ph, size, dot);
                if !known {
                    self.lose(format!("the pattern of {owner} is replaced by another one"));
                }
                image
            }
            "blipFill" => {
                return self
                    .image(owner, fill, origin, size)
                    .map_or(Paint::None, Paint::Fields)
            }
            _ => return Paint::None,
        };
        self.picture_fill(owner, &image)
            .map_or(Paint::None, Paint::Fields)
    }

    fn picture_fill(&mut self, owner: &str, image: &RgbaImage) -> Option<Map<String, Value>> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let path = image
            .write_to(&mut bytes, image::ImageFormat::Png)
            .map_err(|error| error.to_string())
            .and_then(|()| {
                let key = format!("made {}", self.media.extracted.len());
                self.media.store(key, "png", bytes.get_ref())
            });
        match path {
            Ok(path) => Some(source_fields(&path, "image")),
            Err(error) => {
                self.lose(format!("the fill of {owner} is not imported: {error}"));
                None
            }
        }
    }

    fn look<'n>(&mut self, chain: &Chain<'n>, context: Context<'n>, rect: &Rect) -> Look<'n>
    where
        'a: 'n,
    {
        let theme = self.theme;
        let scale = self.deck.scale;
        let name = shape_name(chain.0[0].0);
        let owner = format!("shape {name}");
        let own = chain
            .properties()
            .find_map(|(node, origin)| Some((paint::fill_child(node)?, origin)));
        let index = |reference: Option<Node>| {
            number(reference, "idx").map_or(0, |index| index.max(0.0) as usize)
        };
        let fill = match own {
            Some((fill, _)) if is(&fill, "grpFill") => match context.fill {
                Some((fill, origin)) => self.paint(fill, origin, None, rect, &owner),
                None => Paint::None,
            },
            Some((fill, origin)) => self.paint(fill, origin, None, rect, &owner),
            None => {
                let reference = chain.style("fillRef");
                let ph = reference.and_then(|node| theme.color(node, None));
                match theme.fill(index(reference)) {
                    Some(fill) => self.paint(fill, Origin::Theme, ph.as_deref(), rect, &owner),
                    None => Paint::None,
                }
            }
        };
        let lines = chain
            .properties()
            .filter_map(|(node, _)| child(node, "ln"))
            .collect::<Vec<_>>();
        let reference = chain.style("lnRef");
        let styled = theme.style("lnStyleLst", index(reference));
        let ph = reference.and_then(|node| theme.color(node, None));
        let own = lines.iter().find_map(|line| paint::fill_child(*line));
        let color = match own.or_else(|| styled.and_then(paint::fill_child)) {
            Some(fill) if is(&fill, "gradFill") => {
                let stops = paint::stops(fill, theme, ph.as_deref());
                self.lose(format!("the outline of {owner} gets one colour"));
                stops.get(stops.len() / 2).map(|(_, color)| color.clone())
            }
            Some(fill) if is(&fill, "pattFill") => {
                child(fill, "fgClr").and_then(|node| theme.color(node, ph.as_deref()))
            }
            Some(fill) => theme.color(fill, ph.as_deref()),
            None => None,
        };
        let has = |name: &str| lines.iter().find(|line| child(**line, name).is_some());
        let stroke = color.map(|color| Stroke {
            color,
            width: shapes::line_width(
                lines.iter().find(|line| line.has_attribute("w")).copied(),
                styled,
                scale,
            ),
            style: shapes::dash(
                has("prstDash")
                    .copied()
                    .or(styled)
                    .and_then(|line| child(line, "prstDash"))
                    .and_then(|dash| dash.attribute("val"))
                    .or(has("custDash").map(|_| "dash")),
            ),
            line: has("headEnd").or(has("tailEnd")).copied(),
        });
        let list = chain
            .properties()
            .find_map(|(node, _)| child(node, "effectLst"));
        let reference = chain.style("effectRef");
        let ph = reference.and_then(|node| theme.color(node, None));
        let list = list.or_else(|| {
            child(
                theme.style("effectStyleLst", index(reference))?,
                "effectLst",
            )
        });
        let effects = match list {
            Some(list) => self.effects(list, ph.as_deref(), rect, &owner),
            None => Map::new(),
        };
        let depth = ["bevelT", "bevelB", "extrusionClr"];
        if chain
            .properties()
            .filter_map(|(node, _)| child(node, "sp3d"))
            .any(|node| depth.iter().any(|name| child(node, name).is_some()))
        {
            self.lose(format!("the 3-D effect of {owner} is not imported"));
        }
        Look {
            name,
            fill,
            stroke,
            effects,
        }
    }

    fn effects(
        &mut self,
        list: Node,
        ph: Option<&str>,
        rect: &Rect,
        owner: &str,
    ) -> Map<String, Value> {
        let size = (rect.w, rect.h);
        let (effects, lost) =
            paint::effects(list, self.theme, ph, size, rect.rotation, self.deck.scale);
        for effect in lost {
            self.lose(format!("the {effect} of {owner} is not imported"));
        }
        effects
    }

    fn shape<'n>(&mut self, shape: Node<'n, 'n>, context: Context<'n>)
    where
        'a: 'n,
    {
        let name = shape_name(shape);
        let found = placeholder(shape);
        let chain = self.chain(shape, found.as_ref());
        let Some(rect) = self.place(&chain, context) else {
            if child(shape, "txBody").is_some_and(|body| !pptx_text::plain_text(body).is_empty()) {
                self.lose(format!("shape {name} has no position and is not imported"));
            }
            return;
        };
        let mut look = self.look(&chain, context, &rect);
        // The picture of a formula in a shape also shows the outline and effects of that shape.
        if shape
            .descendants()
            .any(|node| is(&node, "spLocks") && node.attribute("noTextEdit") == Some("1"))
            && matches!(look.fill, Paint::Fields(_))
        {
            look.stroke = None;
            look.effects = Map::new();
        }
        let bare = matches!(look.fill, Paint::None) && look.stroke.is_none();
        let geometry = chain
            .geometry()
            .or_else(|| chain.properties().next().map(|(node, _)| node));
        let mut area = None;
        if let Some(geometry) = geometry {
            match shapes::layers(geometry, &look, &rect, self.deck.scale) {
                Ok((layers, text)) => {
                    area = text;
                    for layer in layers {
                        self.push(layer);
                    }
                }
                Err(reason) => self.lose(format!("shape {name}: {reason}")),
            }
        }
        let bodies = chain
            .0
            .iter()
            .filter_map(|(node, _)| child(*node, "txBody"))
            .collect::<Vec<_>>();
        let Some(body) = child(shape, "txBody") else {
            return;
        };
        let style_name = match found.as_ref().map(|found| found.kind.as_str()) {
            Some("title") => "titleStyle",
            Some("body") => "bodyStyle",
            _ => "otherStyle",
        };
        let master_style = self
            .master
            .descendants()
            .find(|node| is(node, "txStyles"))
            .and_then(|node| child(node, style_name));
        let properties = bodies
            .iter()
            .filter_map(|body| child(*body, "bodyPr"))
            .collect::<Vec<_>>();
        let at = format!("slide {}", self.number);
        let source = Source {
            body,
            near: bodies
                .iter()
                .filter_map(|body| child(*body, "lstStyle"))
                .collect(),
            fallback: Fallback {
                color: chain
                    .style("fontRef")
                    .and_then(|node| self.theme.color(node, None)),
                ..Fallback::default()
            },
            far: if found.is_some() {
                master_style
                    .into_iter()
                    .chain(self.default_text())
                    .collect()
            } else {
                self.default_text()
                    .into_iter()
                    .chain(master_style)
                    .collect()
            },
            slide: self.number,
            scale: self.deck.scale,
            frame: Frame::new(&properties, self.deck.scale, self.report, &at),
        };
        let turn = properties
            .iter()
            .find_map(|node| number(Some(*node), "rot"))
            .unwrap_or(0.0)
            / 60_000.0;
        let mut rect = rect.text(area.unwrap_or([0.0, 0.0, rect.w, rect.h]), 0.0);
        rect.rotation = (rect.rotation + turn).rem_euclid(360.0);
        if properties
            .first()
            .and_then(|node| node.attribute("upright"))
            == Some("1")
        {
            rect.rotation = 0.0;
        }
        if let Some(text) = child(shape, "txXfrm").and_then(|xfrm| context.space.place(xfrm)) {
            rect = text;
        }
        let own = child(shape, "txBody")
            .and_then(|body| body.descendants().find(|node| is(node, "rPr")))
            .and_then(|run| child(run, "effectLst"));
        let effects = own.map(|list| self.effects(list, None, &rect, &format!("text {name}")));
        let shadow = effects.as_ref().or_else(|| bare.then_some(&look.effects));
        // Every shape has a text body, but an empty one only matters where text is meant to come.
        let for_text = matches!(style_name, "titleStyle" | "bodyStyle")
            || shape
                .descendants()
                .any(|node| is(&node, "cNvSpPr") && node.attribute("txBox") == Some("1"));
        let layer = self.text(&text_name(shape), &source, &rect, shadow);
        if let Some(layer) = layer.filter(|layer| for_text || layer["text"] != "") {
            self.push(layer);
        }
    }

    fn default_text(&self) -> Option<Node<'a, 'a>> {
        self.presentation
            .descendants()
            .find(|node| is(node, "defaultTextStyle"))
    }

    /// A text layer in `rect`, or `None` for a text body without paragraphs.
    fn text(
        &mut self,
        name: &str,
        source: &Source,
        rect: &Rect,
        shadow: Option<&Map<String, Value>>,
    ) -> Option<Value> {
        let content = pptx_text::convert(source, self.theme, &self.media.text, self.report)?;
        let mut style = content.style;
        let turn = source.frame.turn;
        let [left, top, right, bottom] = source.frame.margins;
        let margins = match turn {
            90.0 => [top, right, bottom, left],
            -90.0 => [bottom, left, top, right],
            _ => [left, top, right, bottom],
        };
        for (side, margin) in ["Left", "Top", "Right", "Bottom"].iter().zip(margins) {
            style.insert(format!("textMargin{side}"), json!(margin.round()));
        }
        for (key, value) in shadow.into_iter().flatten() {
            if key.starts_with("shadow") {
                style.insert(key.clone(), value.clone());
            }
        }
        let mut layer = json!({
            "name": name, "type": "Text", "role": "custom", "text": content.text,
            "textStyle": style, "fillEnabled": false, "fillType": "none",
        });
        if let Some(runs) = content.runs {
            layer["textRuns"] = json!(runs);
        }
        let rect = rect.text([0.0, 0.0, rect.w, rect.h], turn);
        self.media
            .text
            .fit(&mut layer, &rect, source.frame.wrap, self.report);
        Some(layer)
    }

    fn picture<'n>(&mut self, picture: Node<'n, 'n>, context: Context<'n>)
    where
        'a: 'n,
    {
        let name = shape_name(picture);
        let found = placeholder(picture);
        let chain = self.chain(picture, found.as_ref());
        let Some(rect) = self.place(&chain, context) else {
            self.lose(format!(
                "picture {name} has no position and is not imported"
            ));
            return;
        };
        let video = match self.recording(picture, &name) {
            Some(("audio", _)) => return,
            Some((_, path)) => Some(path),
            None => None,
        };
        let size = (
            rect.w.round().clamp(1.0, 4096.0) as u32,
            rect.h.round().clamp(1.0, 4096.0) as u32,
        );
        let fields = match (video, child(picture, "blipFill")) {
            (Some(path), _) => source_fields(&path, "video"),
            (None, Some(fill)) => {
                match self.image(&format!("picture {name}"), fill, Origin::Own, size) {
                    Some(fields) => fields,
                    None => return,
                }
            }
            (None, None) => {
                self.lose(format!("picture {name} has no embedded image"));
                return;
            }
        };
        let mut look = self.look(&chain, context, &rect);
        let geometry = chain.geometry();
        let plain = look.stroke.is_none()
            && look.effects.is_empty()
            && geometry.is_none_or(|node| {
                child(node, "prstGeom").and_then(|node| node.attribute("prst")) == Some("rect")
            });
        if let (false, Some(geometry)) = (plain, geometry) {
            // The picture fills its shape, and shows a colour behind its transparent parts.
            if !matches!(look.fill, Paint::None) {
                self.shape_layers(geometry, &look, &rect);
                look.stroke = None;
                look.effects = Map::new();
            }
            look.fill = Paint::Fields(fields);
            self.shape_layers(geometry, &look, &rect);
            return;
        }
        let mut layer = json!({
            "name": name, "type": "Media", "role": "custom", "mediaTitle": name,
        });
        shapes::extend(&mut layer, &fields);
        // A video keeps its whole picture, so its crop is a setting. It counts from the full size.
        let crop = child(picture, "blipFill")
            .and_then(|fill| edges(child(fill, "srcRect")))
            .filter(|_| layer["mediaType"] == "video")
            .map(|edges| edges.map(|edge| edge.max(0.0)))
            .filter(|[left, top, right, bottom]| left + right < 1.0 && top + bottom < 1.0);
        let mut rect = rect;
        if let Some([left, top, right, bottom]) = crop {
            let (w, h) = (rect.w / (1.0 - left - right), rect.h / (1.0 - top - bottom));
            layer["mediaCrop"] = json!(true);
            for (side, inset) in [
                ("Left", left * w),
                ("Top", top * h),
                ("Right", right * w),
                ("Bottom", bottom * h),
            ] {
                layer[format!("mediaCrop{side}")] = json!(inset.round());
            }
            rect = rect.part([-left * w, -top * h, (1.0 - left) * w, (1.0 - top) * h]);
        }
        shapes::place(&mut layer, &rect);
        self.push(layer);
    }

    fn shape_layers(&mut self, geometry: Node, look: &Look, rect: &Rect) {
        match shapes::layers(geometry, look, rect, self.deck.scale) {
            Ok((layers, _)) => {
                for layer in layers {
                    self.push(layer);
                }
            }
            Err(reason) => self.lose(format!("shape {}: {reason}", look.name)),
        }
    }

    /// The video or audio file of a picture. Audio plays as an action of the slide.
    fn recording(&mut self, picture: Node, name: &str) -> Option<(&'static str, PathBuf)> {
        let reference = picture.descendants().find(|node| {
            matches!(
                node.tag_name().name(),
                "videoFile" | "audioFile" | "wavAudioFile" | "quickTimeFile" | "audioCd"
            )
        })?;
        let kind = match reference.tag_name().name() {
            "videoFile" | "quickTimeFile" => "video",
            _ => "audio",
        };
        let relationship = picture
            .descendants()
            .filter(|node| is(node, "media"))
            .filter_map(|node| node.attribute((REL_NS, "embed")))
            .chain(
                ["link", "embed"]
                    .map(|name| reference.attribute((REL_NS, name)))
                    .into_iter()
                    .flatten(),
            )
            .filter_map(|id| self.relationships[0].get(id))
            .find(|relationship| !relationship.external);
        let Some(part) = relationship.map(|relationship| relationship.target.clone()) else {
            self.lose(format!(
                "{kind} {name} is a file or web page outside the presentation and is not imported"
            ));
            return None;
        };
        match self.media.recording(self.package, &part, kind) {
            Ok(path) => {
                if kind == "audio" {
                    let source = source_fields(&path, kind);
                    self.actions.push(json!({
                        "id": uuid::Uuid::new_v4().to_string(), "type": "media", "title": name,
                        "targetId": uuid::Uuid::new_v5(
                            &uuid::Uuid::NAMESPACE_URL,
                            path.to_string_lossy().as_bytes(),
                        ).to_string(),
                        "details": {
                            "mediaType": "audio", "sourceUrl": source["sourceUrl"],
                            "sourcePath": source["sourcePath"], "backgroundBehavior": "background",
                        },
                    }));
                }
                Some((kind, path))
            }
            Err(error) => {
                self.lose(format!("{kind} {name} is not imported: {error}"));
                None
            }
        }
    }

    /// The layer fields that show a `blipFill`, or `None` after reporting why it cannot be shown.
    fn image(
        &mut self,
        owner: &str,
        fill: Node,
        origin: Origin,
        size: (u32, u32),
    ) -> Option<Map<String, Value>> {
        let blip = child(fill, "blip");
        // Canva stores vector graphics only in the SVG extension of the blip.
        let relationship = blip
            .and_then(|blip| {
                blip.attribute((REL_NS, "embed")).or_else(|| {
                    blip.descendants()
                        .find(|node| is(node, "svgBlip"))?
                        .attribute((REL_NS, "embed"))
                })
            })
            .and_then(|id| self.relationships[origin as usize].get(id))
            .filter(|relationship| !relationship.external);
        let Some(part) = relationship.map(|relationship| relationship.target.clone()) else {
            self.lose(format!("{owner} has no embedded image"));
            return None;
        };
        let theme = self.theme;
        let tile = child(fill, "tile");
        let stretch = child(fill, "stretch").and_then(|stretch| child(stretch, "fillRect"));
        // `fillRect` places the picture in the shape; the cut is the shape seen from the picture.
        let placed = edges(stretch).map(|[l, t, r, b]| {
            let (w, h) = (1.0 - l - r, 1.0 - t - b);
            [-l / w, -t / h, -r / w, -b / h]
        });
        let cuts = edges(child(fill, "srcRect"))
            .into_iter()
            .chain(placed)
            .collect::<Vec<_>>();
        let recolored = blip.filter(|blip| paint::is_recolored(*blip));
        let pixel = EMU_PER_INCH / 96.0 * self.deck.scale;
        let change = |image: DynamicImage| {
            let mut image = cuts
                .iter()
                .try_fold(image, |image, edges| cut(&image, *edges))?;
            if let Some(blip) = recolored {
                let mut pixels = image.to_rgba8();
                paint::recolor(blip, theme, &mut pixels);
                image = pixels.into();
            }
            if let Some(tile) = tile {
                image = paint::tiled(&image.to_rgba8(), tile, size, pixel).into();
            }
            Ok(image)
        };
        let mut key = format!("{cuts:?}");
        if let Some(blip) = recolored {
            key.push_str(&blip.document().input_text()[blip.range()]);
        }
        if let Some(tile) = tile {
            key.push_str(&format!(
                "{size:?}{}",
                &tile.document().input_text()[tile.range()]
            ));
        }
        let changed = !cuts.is_empty() || recolored.is_some() || tile.is_some();
        let path = match self.media.extract(
            self.package,
            &part,
            &key,
            changed.then_some(&change as &dyn Fn(DynamicImage) -> Result<DynamicImage, String>),
        ) {
            Ok(path) => path,
            Err(error) => {
                self.lose(format!("{owner} is not imported: {error}"));
                return None;
            }
        };
        let mut fields = source_fields(&path, "image");
        let alpha = blip.and_then(|blip| child(blip, "alphaModFix"));
        if let Some(amount) = alpha
            .and_then(|alpha| alpha.attribute("amt"))
            .and_then(super::pptx_package::fraction)
        {
            fields.insert("opacity".into(), json!((amount * 100.0).clamp(0.0, 100.0)));
        }
        Some(fields)
    }

    fn group<'n>(&mut self, group: Node<'n, 'n>, context: Context<'n>, decoration: bool)
    where
        'a: 'n,
    {
        let name = shape_name(group);
        let properties = child(group, "grpSpPr");
        let xfrm = properties.and_then(|properties| child(properties, "xfrm"));
        let fill = match properties.and_then(paint::fill_child) {
            Some(fill) if !is(&fill, "grpFill") => Some((fill, Origin::Own)),
            _ => context.fill,
        };
        let Some(xfrm) = xfrm else {
            // A group without a transform uses the coordinates around it.
            self.walk(group, Context { fill, ..context }, decoration);
            return;
        };
        let (extent, offset) = (child(xfrm, "chExt"), child(xfrm, "chOff"));
        let (Some(frame), Some(cw), Some(ch)) = (
            context.space.place(xfrm),
            number(extent, "cx").filter(|value| *value >= 0.0),
            number(extent, "cy").filter(|value| *value >= 0.0),
        ) else {
            self.lose(format!(
                "group {name} has no usable transform and is not imported"
            ));
            return;
        };
        // Content on one line has no size in the other direction, and so nothing to scale there.
        let ratio = |size: f64, content: f64, outer: f64| {
            if content > 0.0 {
                size / content
            } else {
                outer
            }
        };
        let scale = (
            ratio(frame.w, cw, context.space.scale.0),
            ratio(frame.h, ch, context.space.scale.1),
        );
        let space = Space {
            scale,
            origin: (
                -number(offset, "x").unwrap_or(0.0) * scale.0,
                -number(offset, "y").unwrap_or(0.0) * scale.1,
            ),
            frame,
        };
        self.walk(group, Context { space, fill }, decoration);
    }

    /// A table, chart, diagram or embedded document.
    fn frame<'n>(&mut self, node: Node<'n, 'n>, context: Context<'n>)
    where
        'a: 'n,
    {
        let name = shape_name(node);
        let data = node.descendants().find(|data| is(data, "graphicData"));
        let uri = data
            .and_then(|data| data.attribute("uri"))
            .unwrap_or_default();
        let Some(rect) = child(node, "xfrm").and_then(|xfrm| context.space.place(xfrm)) else {
            self.lose(format!("object {name} has no position and is not imported"));
            return;
        };
        let content = data.and_then(|data| data.children().find(Node::is_element));
        match (uri.rsplit('/').next(), content) {
            (Some("table"), Some(table)) => self.table(&name, table, &rect),
            (Some("chart"), Some(chart)) => {
                let part = chart
                    .attribute((REL_NS, "id"))
                    .and_then(|id| self.relationships[0].get(id))
                    .map(|relationship| relationship.target.clone());
                let result = part
                    .ok_or_else(|| "its data is missing".to_string())
                    .and_then(|part| self.chart(&name, &part, &rect));
                if let Err(reason) = result {
                    self.lose(format!("chart {name} is not imported: {reason}"));
                }
            }
            (Some("diagram"), Some(ids)) => {
                if let Err(reason) = self.diagram(ids, &rect) {
                    self.lose(format!("SmartArt {name} is not imported: {reason}"));
                }
            }
            _ => {
                // An embedded document brings the picture that PowerPoint shows for it.
                let picture = data
                    .into_iter()
                    .flat_map(|data| data.descendants())
                    .rfind(|node| is(node, "pic"));
                match picture {
                    Some(picture) => self.picture(picture, context),
                    None => self.lose(format!("embedded object {name} is not imported")),
                }
            }
        }
    }

    /// The shapes that PowerPoint drew for a SmartArt diagram.
    fn diagram(&mut self, ids: Node, rect: &Rect) -> Result<(), String> {
        let missing =
            || "it has no saved drawing; open and save the file in PowerPoint".to_string();
        let data = ids
            .attribute((REL_NS, "dm"))
            .and_then(|id| self.relationships[0].get(id))
            .ok_or_else(missing)?
            .target
            .clone();
        let data = self.package.text(&data)?;
        let data = parse(&data)?;
        let part = data
            .descendants()
            .find(|node| is(node, "dataModelExt"))
            .and_then(|node| node.attribute("relId"))
            .and_then(|id| self.relationships[0].get(id))
            .ok_or_else(missing)?
            .target
            .clone();
        let text = self.package.text(&part)?;
        let document = parse(&text)?;
        let tree = document
            .descendants()
            .find(|node| is(node, "spTree"))
            .ok_or_else(missing)?;
        let relationships = Rc::new(self.package.relationships(&part)?);
        let outer = std::mem::replace(&mut self.relationships[0], relationships);
        let owners = std::mem::take(&mut self.owners);
        let scale = self.deck.scale;
        let space = Space {
            scale: (scale, scale),
            origin: (0.0, 0.0),
            frame: *rect,
        };
        self.walk(tree, Context { space, fill: None }, false);
        self.relationships[0] = outer;
        self.owners = owners;
        Ok(())
    }

    /// The background of the slide: a colour, or a layer that covers the slide.
    fn background(&mut self, documents: [&'a Document<'a>; 3]) -> String {
        const WHITE: &str = "#FFFFFF";
        let found = documents
            .iter()
            .zip([Origin::Own, Origin::Layout, Origin::Master])
            .find_map(|(document, origin)| {
                let node = document.descendants().find(|node| is(node, "bg"))?;
                Some((node, origin))
            });
        let Some((background, origin)) = found else {
            return WHITE.into();
        };
        let rect = Rect {
            w: self.deck.width,
            h: self.deck.height,
            ..Space::slide(1.0).frame
        };
        let theme = self.theme;
        let paint = if let Some(fill) = child(background, "bgPr").and_then(paint::fill_child) {
            self.paint(fill, origin, None, &rect, "the background")
        } else {
            let reference = child(background, "bgRef");
            let color = reference.and_then(|node| theme.color(node, None));
            let index = number(reference, "idx").unwrap_or(0.0) as usize;
            match theme.fill(index) {
                Some(fill) => self.paint(
                    fill,
                    Origin::Theme,
                    color.as_deref(),
                    &rect,
                    "the background",
                ),
                None => Paint::None,
            }
        };
        match paint {
            Paint::None => WHITE.into(),
            Paint::Color(color) => color,
            fill => {
                let look = Look {
                    name: "Background".into(),
                    fill,
                    stroke: None,
                    effects: Map::new(),
                };
                self.shape_layers(background, &look, &rect);
                WHITE.into()
            }
        }
    }
}

fn notes(text: &str) -> Result<String, String> {
    let document = parse(text)?;
    Ok(document
        .descendants()
        .filter(|node| is(node, "sp"))
        .filter(|node| placeholder(*node).is_some_and(|found| found.kind == "body"))
        .filter_map(|node| child(node, "txBody"))
        .map(pptx_text::plain_text)
        .collect::<Vec<_>>()
        .join("\n"))
}

fn tree<'n>(document: &'n Document<'n>) -> Option<Node<'n, 'n>> {
    document.descendants().find(|node| is(node, "spTree"))
}

fn waits_for_click(slide: &Value) -> bool {
    let layers = slide["layers"].as_array().into_iter().flatten();
    layers
        .flat_map(|layer| {
            let lines = layer["textReveal"]["children"].as_array();
            [&layer["build"], &layer["buildOut"]]
                .into_iter()
                .chain(lines.into_iter().flatten())
        })
        .any(|build| build["start"] == "on-click")
}

pub fn convert_slide(
    package: &mut Package,
    part: &str,
    number: usize,
    deck: &Deck,
    media: &mut Media,
    report: &mut Report,
) -> Result<Value, String> {
    let relationships = package.relationships(part)?;
    let missing = |what: &str| format!("PowerPoint slide {part} has no {what}.");
    let layout_part = related(&relationships, "/slideLayout")
        .ok_or_else(|| missing("layout"))?
        .to_string();
    let layout_relationships = package.relationships(&layout_part)?;
    let master_part = related(&layout_relationships, "/slideMaster")
        .ok_or_else(|| missing("master"))?
        .to_string();
    let master_relationships = package.relationships(&master_part)?;
    let theme_part = related(&master_relationships, "/theme")
        .ok_or_else(|| missing("theme"))?
        .to_string();
    let theme_relationships = package.relationships(&theme_part)?;
    let notes_text = match related(&relationships, "/notesSlide") {
        Some(notes_part) => Some(package.text(notes_part)?),
        None => None,
    };
    let slide_text = package.text(part)?;
    let layout_text = package.text(&layout_part)?;
    let master_text = package.text(&master_part)?;
    let theme_text = package.text(&theme_part)?;
    let (slide, layout, master, theme_document, presentation) = (
        parse(&slide_text)?,
        parse(&layout_text)?,
        parse(&master_text)?,
        parse(&theme_text)?,
        parse(&deck.presentation)?,
    );
    let theme = Theme::new(&theme_document, [&slide, &layout, &master]);
    let own_tree = tree(&slide).ok_or_else(|| missing("shape tree"))?;
    let context = Context {
        space: Space::slide(deck.scale),
        fill: None,
    };
    let own = [
        relationships,
        layout_relationships,
        master_relationships,
        theme_relationships,
    ]
    .map(Rc::new);
    let mut walker = Walker {
        package,
        media,
        report,
        theme: &theme,
        relationships: own.clone(),
        deck,
        layout: &layout,
        master: &master,
        presentation: &presentation,
        number,
        layers: Vec::new(),
        actions: Vec::new(),
        owners: HashMap::new(),
    };
    let background = walker.background([&slide, &layout, &master]);
    let shows = |document: &Document| {
        !matches!(
            document.root_element().attribute("showMasterSp"),
            Some("0" | "false")
        )
    };
    if shows(&slide) {
        for (document, origin, visible) in [
            (&master, Origin::Master, shows(&layout)),
            (&layout, Origin::Layout, true),
        ] {
            if let Some(tree) = tree(document).filter(|_| visible) {
                walker.relationships[0] = own[origin as usize].clone();
                walker.walk(tree, context, true);
            }
        }
    }
    walker.relationships[0] = own[0].clone();
    walker.owners.clear();
    let first = walker.layers.len();
    walker.walk(own_tree, context, false);
    let (mut layers, actions, owners) = (walker.layers, walker.actions, walker.owners);
    if let Some(timing) = slide.descendants().find(|node| is(node, "timing")) {
        for lost in builds::apply(timing, &owners, &mut layers) {
            report.push(format!("slide {number}: {lost}"));
        }
    }
    let order = layers
        .iter()
        .map(|layer| layer["id"].clone())
        .collect::<Vec<_>>();
    let mut item = json!({
        "id": format!("slide-{number}"), "name": format!("Slide {number}"), "width": deck.width as u32, "height": deck.height as u32,
        "content": "", "text": "", "background": background, "backgroundEnabled": true,
    });
    if slide.root_element().attribute("show") == Some("0") {
        item["disabled"] = json!(true);
    }
    if let Some(node) = slide.descendants().find(|node| is(node, "transition")) {
        let (value, lost) = transition::convert(node);
        if let Some(value) = value {
            item["transition"] = value;
        }
        for lost in lost {
            report.push(format!("slide {number}: {lost}"));
        }
    }
    // The first text of the slide is its main text; an empty box only when there is no other.
    let texts = || (first..layers.len()).filter(|index| layers[*index]["type"] == "Text");
    let main = texts()
        .find(|index| layers[*index]["text"] != "")
        .or_else(|| texts().next());
    if let Some(layer) = main.and_then(|index| layers.get_mut(index)) {
        layer["role"] = json!("slide-text");
        item["primaryTextLayerId"] = layer["id"].clone();
        item["content"] = layer["text"].clone();
        item["text"] = layer["text"].clone();
        if let Some(runs) = layer
            .as_object_mut()
            .and_then(|layer| layer.remove("textRuns"))
        {
            item["contentRuns"] = runs;
        }
    }
    if theme.unsupported.get() {
        report.push("an uncommon colour transform is not applied".to_string());
    }
    if let Some(text) = notes_text {
        let text = notes(&text)?;
        if !text.trim().is_empty() {
            item["notes"] = json!(text);
        }
    }
    if !actions.is_empty() {
        item["actions"] = json!(actions);
    }
    item["layers"] = json!(layers);
    item["themeLayerOrder"] = json!(order);
    if let Some(node) = slide.descendants().find(|node| is(node, "transition")) {
        if matches!(node.attribute("advClick"), Some("0" | "false")) {
            report.push(
                "some slides ignore clicks in PowerPoint; here a click always goes to the next slide"
                    .to_string(),
            );
        }
        let timing = slide.descendants().find(|node| is(node, "timing"));
        if let Some(timer) = transition::advance(node, timing, &item) {
            if deck.timings {
                if waits_for_click(&item) {
                    report.push(format!(
                        "slide {number}: it advances by itself, but its animations still wait for a click"
                    ));
                }
                crate::authoring::set_completion(&mut item, &timer);
            } else {
                report.push(
                    "the slide timings are not imported, because the slide show is set to ignore them"
                        .to_string(),
                );
            }
        }
    }
    Ok(item)
}

//! Editable Orbit layers for DrawingML shapes, in slide pixels.
#[path = "pptx_geometry.rs"]
pub(super) mod geometry;
use super::super::pptx_package::real;
use super::paint::Paint;
use super::{child, number, shaded, Node, Rect};
use geometry::{Geometry, Outline};
use serde_json::{json, Map, Value};

type Point = (f64, f64);

pub(super) struct Stroke<'n> {
    pub color: String,
    pub width: f64,
    pub style: &'static str,
    /// The `a:ln` with the arrowheads, if any.
    pub line: Option<Node<'n, 'n>>,
}

/// How a shape looks besides its outline.
pub(super) struct Look<'n> {
    pub name: String,
    pub fill: Paint,
    pub stroke: Option<Stroke<'n>>,
    pub effects: Map<String, Value>,
}

pub(super) fn dash(name: Option<&str>) -> &'static str {
    match name {
        None | Some("solid") => "solid",
        Some("dot" | "sysDot") => "square",
        Some("lgDash" | "lgDashDot" | "lgDashDotDot") => "long",
        _ => "short",
    }
}

impl Look<'_> {
    /// The fill as layer fields.
    pub fn fields(&self) -> Option<Map<String, Value>> {
        let layer = self.layer(true, 0.0, false)?;
        let fields = layer.as_object()?.iter();
        Some(
            fields
                .filter(|(key, _)| !matches!(key.as_str(), "name" | "type" | "role"))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        )
    }

    /// A layer without geometry. `shade` darkens or lightens the fill of one face.
    fn layer(&self, filled: bool, shade: f64, stroked: bool) -> Option<Value> {
        let mut layer = json!({
            "name": self.name, "type": "Shape", "role": "decoration",
            "fillEnabled": false, "fillType": "none", "fill": "", "strokeEnabled": false,
        });
        let mut visible = false;
        match &self.fill {
            Paint::Color(color) if filled => {
                let color = if shade == 0.0 {
                    color.clone()
                } else {
                    shaded(color, shade)
                };
                layer["fillEnabled"] = json!(true);
                layer["fillType"] = json!("color");
                layer["fillColors"] = json!([color]);
                layer["fill"] = json!(color);
                visible = true;
            }
            Paint::Fields(fields) if filled => {
                extend(&mut layer, fields);
                visible = true;
            }
            _ => {}
        }
        if let Some(stroke) = self.stroke.as_ref().filter(|_| stroked) {
            layer["strokeEnabled"] = json!(true);
            layer["strokeStyle"] = json!(stroke.style);
            layer["stroke"] = json!(format!("{}px {}", stroke.width, stroke.color));
            layer["strokeColor"] = json!(stroke.color);
            layer["strokeWidth"] = json!(stroke.width);
            visible = true;
        }
        if filled {
            extend(&mut layer, &self.effects);
        }
        visible.then_some(layer)
    }
}

pub(super) fn extend(layer: &mut Value, fields: &Map<String, Value>) {
    for (key, value) in fields {
        layer[key] = value.clone();
    }
}

/// Writes position, rotation and mirroring of `rect`.
pub fn place(layer: &mut Value, rect: &Rect) {
    layer["bounds"] = rect.bounds();
    layer["rotation"] = json!(rect.rotation);
    if rect.flip_h {
        layer["flipX"] = json!(true);
    }
    if rect.flip_v {
        layer["flipY"] = json!(true);
    }
}

fn coordinates(point: &Value) -> Point {
    let number = |key: &str| point[key].as_f64().unwrap_or_default();
    (number("x"), number("y"))
}

/// Adds an outline in the coordinates of `rect`. Bounds clip the fill, so an outline that reaches
/// outside its shape gets bounds of its own.
fn trace(layer: &mut Value, rect: &Rect, points: &[Value], closed: bool) {
    let mut low = (0.0f64, 0.0f64);
    let mut high = (rect.w, rect.h);
    for (x, y) in points.iter().map(coordinates) {
        low = (low.0.min(x), low.1.min(y));
        high = (high.0.max(x), high.1.max(y));
    }
    let area = rect.part([low.0, low.1, high.0, high.1]);
    let mut points = points.to_vec();
    if low != (0.0, 0.0) {
        for point in &mut points {
            for key in ["q0", "q1"] {
                let (x, y) = coordinates(&point[key]);
                point[key] = json!({"x": x - low.0, "y": y - low.1});
            }
            let (x, y) = coordinates(point);
            point["x"] = json!(x - low.0);
            point["y"] = json!(y - low.1);
        }
    }
    place(layer, &area);
    layer["shape"] = json!(if closed { "freeform" } else { "stroke" });
    layer["pathCoordinateSpace"] = json!("local");
    layer["pathPoints"] = json!(points);
    layer["closedPath"] = json!(closed);
    // Only the inner half of the outline of a closed path is visible.
    if let Some(width) = layer["strokeWidth"].as_f64().filter(|_| closed) {
        let color = layer["strokeColor"].as_str().unwrap_or_default();
        layer["stroke"] = json!(format!("{}px {color}", width * 2.0));
        layer["strokeWidth"] = json!(width * 2.0);
    }
}

/// Several outlines as one, joined by lines that run back over themselves and so add no area.
fn joined(outlines: &[Outline]) -> Vec<Value> {
    let corner = |point: &Value| {
        let (x, y) = coordinates(point);
        let handle = json!({"x": x, "y": y});
        json!({"x": x, "y": y, "q0": handle, "q1": handle, "curved": false})
    };
    let mut points: Vec<Value> = Vec::new();
    for (outline, _) in outlines {
        points.extend(outline.iter().cloned());
        points.push(corner(&outline[0]));
        // A curved neighbour needs handles at both ends; the bridge itself stays straight.
        if outlines.len() > 1 {
            points.push(corner(&outlines[0].0[0]));
        }
    }
    points
}

fn anchor((x, y): Point) -> Value {
    json!({"x": x, "y": y, "q0": {"x": x, "y": y}, "q1": {"x": x, "y": y}, "curved": false})
}

/// The head at `tip` of a line that arrives from `from`, and how far it covers the line.
fn arrowhead(
    end: Node,
    tip: Point,
    from: Point,
    stroke: &Stroke,
    rect: &Rect,
    name: &str,
) -> Option<(Value, f64)> {
    let kind = end.attribute("type").filter(|kind| *kind != "none")?;
    let (dx, dy) = (from.0 - tip.0, from.1 - tip.1);
    let distance = dx.hypot(dy);
    if distance == 0.0 {
        return None;
    }
    let (dx, dy) = (dx / distance, dy / distance);
    let factor = |size| match end.attribute(size) {
        Some("sm") => 2.0,
        Some("lg") => 5.0,
        _ => 3.0,
    };
    let width = stroke.width.max(2.0);
    let (length, half) = (factor("len") * width, factor("w") * width / 2.0);
    let at = |along: f64, aside: f64| {
        anchor((
            tip.0 + dx * along - dy * aside,
            tip.1 + dy * along + dx * aside,
        ))
    };
    let mut layer = json!({
        "name": name, "type": "Shape", "role": "decoration", "strokeEnabled": false,
        "fillEnabled": true, "fillType": "color", "fill": stroke.color, "fillColors": [stroke.color],
    });
    let (points, covered) = match kind {
        "arrow" => {
            layer["fillEnabled"] = json!(false);
            layer["fillType"] = json!("none");
            layer["strokeEnabled"] = json!(true);
            layer["strokeStyle"] = json!("solid");
            layer["stroke"] = json!(format!("{}px {}", stroke.width, stroke.color));
            layer["strokeColor"] = json!(stroke.color);
            layer["strokeWidth"] = json!(stroke.width);
            (vec![at(length, half), anchor(tip), at(length, -half)], 0.0)
        }
        "stealth" => (
            vec![
                anchor(tip),
                at(length, half),
                at(length * 0.6, 0.0),
                at(length, -half),
            ],
            length * 0.6,
        ),
        "diamond" => (
            vec![
                at(-length / 2.0, 0.0),
                at(0.0, half),
                at(length / 2.0, 0.0),
                at(0.0, -half),
            ],
            0.0,
        ),
        "oval" => {
            let points = (0..24)
                .map(|index| {
                    let (sin, cos) = (f64::from(index) * std::f64::consts::TAU / 24.0).sin_cos();
                    at(length / 2.0 * cos, half * sin)
                })
                .collect();
            (points, 0.0)
        }
        _ => (
            vec![anchor(tip), at(length, half), at(length, -half)],
            length * 0.9,
        ),
    };
    trace(&mut layer, rect, &points, kind != "arrow");
    Some((layer, covered.min(distance)))
}

/// The heads of an open line. The line itself ends inside them.
fn arrows(points: &mut [Value], stroke: &Stroke, rect: &Rect, name: &str) -> Vec<Value> {
    let Some(line) = stroke.line else {
        return Vec::new();
    };
    let mut heads = Vec::new();
    let last = points.len() - 1;
    for (key, end, next, handle) in [("headEnd", 0, 1, "q1"), ("tailEnd", last, last - 1, "q0")] {
        let Some(node) = child(line, key) else {
            continue;
        };
        let tip = coordinates(&points[end]);
        let toward = Some(coordinates(&points[end][handle]))
            .filter(|point| *point != tip)
            .unwrap_or_else(|| coordinates(&points[next]));
        let Some((head, covered)) = arrowhead(node, tip, toward, stroke, rect, name) else {
            continue;
        };
        let distance = (toward.0 - tip.0).hypot(toward.1 - tip.1);
        points[end]["x"] = json!(tip.0 + (toward.0 - tip.0) * covered / distance);
        points[end]["y"] = json!(tip.1 + (toward.1 - tip.1) * covered / distance);
        heads.push(head);
    }
    heads
}

/// Shapes that Orbit has itself, so they stay adjustable. Orbit draws an outline inside the
/// bounds and PowerPoint on the edge.
fn native(properties: Node, look: &Look, rect: &Rect) -> Option<Option<Value>> {
    let preset = child(properties, "prstGeom")?;
    let adjustment = child(preset, "avLst")
        .into_iter()
        .flat_map(|list| list.children().filter(Node::is_element))
        .next();
    let shape = match (preset.attribute("prst")?, adjustment) {
        ("rect" | "flowChartProcess", _) => "rectangle",
        ("ellipse" | "flowChartConnector", _) => "ellipse",
        ("roundRect", _) => "rounded-rect",
        ("triangle", None) => "triangle",
        ("rtTriangle", _) => "right-triangle",
        ("diamond" | "flowChartDecision", _) => "rhombus",
        _ => return None,
    };
    let Some(mut layer) = look.layer(true, 0.0, true) else {
        return Some(None);
    };
    layer["shape"] = json!(shape);
    if shape == "rounded-rect" {
        let radius = match adjustment.and_then(|guide| guide.attribute("fmla")) {
            None => 16_667.0,
            Some(formula) => real(formula.strip_prefix("val ")?)?,
        };
        layer["shapeSettings"] = json!({"roundness": (radius / 50_000.0).clamp(0.0, 1.0)});
    }
    let outside = look
        .stroke
        .as_ref()
        .map_or(0.0, |stroke| stroke.width / 2.0);
    place(
        &mut layer,
        &rect.part([-outside, -outside, rect.w + outside, rect.h + outside]),
    );
    Some(Some(layer))
}

pub(super) fn layers(
    properties: Node,
    look: &Look,
    rect: &Rect,
    scale: f64,
) -> Result<(Vec<Value>, Option<[f64; 4]>), &'static str> {
    if child(properties, "custGeom").is_none() && child(properties, "prstGeom").is_none() {
        // A placeholder or picture without a shape of its own is a rectangle.
        let mut layer = look.layer(true, 0.0, true);
        if let Some(layer) = &mut layer {
            layer["shape"] = json!("rectangle");
            place(layer, rect);
        }
        return Ok((layer.into_iter().collect(), None));
    }
    if let Some(layer) = native(properties, look, rect) {
        let text = geometry::read(properties, (rect.w, rect.h), scale)?.text;
        return Ok((layer.into_iter().collect(), text));
    }
    let Geometry { parts, text } = geometry::read(properties, (rect.w, rect.h), scale)?;
    let mut layers = Vec::new();
    // Lines are drawn over every filled part, also when they come first.
    let mut lines = Vec::new();
    for mut part in parts {
        part.outlines.retain(|(points, _)| points.len() > 1);
        if part.outlines.is_empty() {
            continue;
        }
        let single = part.outlines.len() == 1;
        let closed = single && part.outlines[0].1;
        if part.filled {
            // An open outline is filled as if it were closed, but its outline stays open.
            if let Some(mut layer) = look.layer(true, part.shade, part.stroked && closed) {
                if closed {
                    trace(&mut layer, rect, &part.outlines[0].0, true);
                } else {
                    trace(&mut layer, rect, &joined(&part.outlines), true);
                }
                let has_fill = layer["fillEnabled"] == true || layer["strokeEnabled"] == true;
                if has_fill {
                    layers.push(layer);
                }
            }
        }
        if !part.stroked || (part.filled && closed) {
            continue;
        }
        for (mut points, closed) in part.outlines {
            let Some(mut layer) = look.layer(false, 0.0, true) else {
                continue;
            };
            let heads = match look.stroke.as_ref().filter(|_| !closed) {
                Some(stroke) => arrows(&mut points, stroke, rect, &look.name),
                None => Vec::new(),
            };
            trace(&mut layer, rect, &points, closed);
            lines.push(layer);
            lines.extend(heads);
        }
    }
    layers.append(&mut lines);
    Ok((layers, text))
}

/// Width of a line in pixels; PowerPoint draws thinner lines as one pixel.
pub(super) fn line_width(line: Option<Node>, style: Option<Node>, scale: f64) -> f64 {
    let width = number(line, "w").or_else(|| number(style, "w"));
    (width.unwrap_or(9525.0) * scale * 100.0)
        .round()
        .clamp(100.0, 400_000.0)
        / 100.0
}

/// A line from the top left to the bottom right corner of `rect`.
pub(super) fn straight(name: &str, rect: &Rect, stroke: &Stroke) -> Value {
    let look = Look {
        name: name.to_string(),
        fill: Paint::None,
        stroke: Some(Stroke {
            color: stroke.color.clone(),
            line: None,
            ..*stroke
        }),
        effects: Map::new(),
    };
    let mut layer = look.layer(false, 0.0, true).unwrap_or_default();
    let points = [anchor((0.0, 0.0)), anchor((rect.w, rect.h))];
    trace(&mut layer, rect, &points, false);
    layer
}

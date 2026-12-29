//! Editable DrawingML geometry and outlines, in slide-local pixels.
use super::{child, is, number, shape_name, Node, Rect, Theme};
use serde_json::{json, Value};

type Point = (f64, f64);

fn point((x, y): Point) -> Value {
    json!({"x":x, "y":y})
}

fn path(layer: &mut Value, points: Vec<Value>, closed: bool) {
    layer["shape"] = json!(if closed { "freeform" } else { "stroke" });
    layer["pathCoordinateSpace"] = json!("local");
    layer["pathPoints"] = json!(points);
    layer["closedPath"] = json!(closed);
}

fn freeform(layer: &mut Value, source: Node, rect: &Rect, size: Point) -> Result<(), &'static str> {
    let dimension = |name| {
        number(Some(source), name)
            .filter(|v| v.is_finite() && *v > 0.)
            .ok_or("invalid path dimensions")
    };
    let (w, h) = (dimension("w")?, dimension("h")?);
    let read = |p: Node| -> Result<Point, &'static str> {
        let x = number(Some(p), "x").ok_or("invalid path x")? / w;
        let y = number(Some(p), "y").ok_or("invalid path y")? / h;
        if !x.is_finite() || !y.is_finite() {
            return Err("invalid path point");
        }
        Ok((
            size.0 * if rect.flip_h { 1. - x } else { x },
            size.1 * if rect.flip_v { 1. - y } else { y },
        ))
    };
    let mut points: Vec<Value> = Vec::new();
    let mut closed = false;
    for command in source.children().filter(Node::is_element) {
        let coords = command
            .children()
            .filter(|p| is(p, "pt"))
            .map(read)
            .collect::<Result<Vec<_>, _>>()?;
        let (end, incoming) = match (command.tag_name().name(), coords.as_slice()) {
            ("moveTo", [p]) if points.is_empty() => (*p, None),
            ("lnTo", [p]) if !points.is_empty() => (*p, None),
            ("cubicBezTo", [a, b, p]) => {
                let last = points.last_mut().ok_or("curve has no start")?;
                last["q1"] = point(*a);
                last["curved"] = json!(true);
                (*p, Some(*b))
            }
            ("close", []) => {
                closed = true;
                continue;
            }
            _ => return Err("unsupported freeform path command"),
        };
        // Orbit requires both handles on anchors next to curved segments.
        let mut anchor = point(end);
        anchor["q0"] = point(incoming.unwrap_or(end));
        anchor["q1"] = point(end);
        anchor["curved"] = json!(incoming.is_some());
        points.push(anchor);
    }
    if points.len() < 2 {
        return Err("incomplete path");
    }
    path(layer, points, closed);
    Ok(())
}

fn paint(
    theme: &Theme,
    properties: Option<Node>,
    reference: Option<Node>,
) -> Result<Option<String>, &'static str> {
    let fill = properties.and_then(|p| {
        p.children().find(|n| {
            n.is_element()
                && matches!(
                    n.tag_name().name(),
                    "noFill" | "solidFill" | "gradFill" | "pattFill" | "blipFill"
                )
        })
    });
    let color = match fill {
        Some(n) if is(&n, "noFill") => return Ok(None),
        Some(n) if is(&n, "solidFill") => n,
        Some(_) => return Err("unsupported shape fill"),
        None => match reference.filter(|r| r.attribute("idx") != Some("0")) {
            Some(n) => n,
            None => return Ok(None),
        },
    };
    theme
        .color(color)
        .map(Some)
        .ok_or("unsupported shape colour")
}

fn arrow(layer: &Value, tip: Point, other: Point, width: f64) -> Result<Value, &'static str> {
    let (dx, dy) = (other.0 - tip.0, other.1 - tip.1);
    let length = dx.hypot(dy);
    if length == 0. {
        return Err("arrow has no direction");
    }
    let scale = (width * 3.).min(length) / length;
    let wing = |sign: f64| {
        point((
            tip.0 + scale * (dx - sign * dy * 0.5),
            tip.1 + scale * (dy + sign * dx * 0.5),
        ))
    };
    let mut head = layer.clone();
    path(&mut head, vec![wing(1.), point(tip), wing(-1.)], false);
    head["strokeStyle"] = json!("solid");
    Ok(head)
}

pub(super) fn layers(
    shape: Node,
    image: Option<Value>,
    rect: &Rect,
    bounds: Value,
    theme: &Theme,
    scale: f64,
) -> Result<Vec<Value>, &'static str> {
    let props = child(shape, "spPr").ok_or("missing shape properties")?;
    let style = child(shape, "style");
    let line = child(props, "ln");
    let reference = |name| style.and_then(|s| child(s, name));
    let preset = child(props, "prstGeom").and_then(|g| g.attribute("prst"));
    let connector = matches!(preset, Some("line" | "straightConnector1"));
    let fill = if connector || image.is_some() {
        None
    } else {
        paint(theme, Some(props), reference("fillRef"))?
    };
    let stroke = paint(theme, line, reference("lnRef"))?;
    if fill.is_none() && stroke.is_none() && image.is_none() {
        return Ok(Vec::new());
    }
    let mut layer = json!({"name":shape_name(shape),"type":"Shape","role":"decoration",
        "bounds":bounds,"rotation":rect.rotation,"fillEnabled":fill.is_some(),
        "fill":fill.as_deref().unwrap_or(""),"fillColors":fill.iter().collect::<Vec<_>>(),
        "fillType":if fill.is_some(){"color"}else{"none"},"strokeEnabled":stroke.is_some()});
    if let Some(Value::Object(image)) = image {
        for (key, value) in image {
            layer[key] = value;
        }
    }
    let width = (number(line, "w").unwrap_or(12700.) * scale).max(1.);
    if let Some(color) = stroke {
        let dash = line
            .and_then(|n| child(n, "prstDash"))
            .and_then(|d| d.attribute("val"));
        layer["strokeStyle"] = json!(match dash {
            Some("dash" | "sysDash") => "short",
            Some("lgDash") => "long",
            Some("dot" | "sysDot") => "square",
            Some("solid") | None => "solid",
            _ => return Err("unsupported outline dash pattern"),
        });
        layer["stroke"] = json!(format!("{width}px {color}"));
        layer["strokeColor"] = json!(color);
        layer["strokeWidth"] = json!(width);
    }
    let w = bounds["width"].as_f64().ok_or("invalid width")?;
    let h = bounds["height"].as_f64().ok_or("invalid height")?;
    let mut extra = Vec::new();
    if let Some(custom) = child(props, "custGeom") {
        let list = child(custom, "pathLst").ok_or("missing path list")?;
        let mut parts = Vec::new();
        // Every path is painted on its own, with or without the fill and outline of the shape.
        for source in list.children().filter(|n| is(n, "path")) {
            let mut part = layer.clone();
            freeform(&mut part, source, rect, (w, h))?;
            if source.attribute("fill") == Some("none") {
                part["fillEnabled"] = json!(false);
                part["fillType"] = json!("none");
            }
            if matches!(source.attribute("stroke"), Some("0" | "false")) {
                part["strokeEnabled"] = json!(false);
            }
            if part["fillEnabled"] == true || part["strokeEnabled"] == true {
                parts.push(part);
            }
        }
        return Ok(parts);
    } else if connector {
        let x = if rect.w == 0. {
            w / 2.
        } else if rect.flip_h {
            w
        } else {
            0.
        };
        let y = if rect.h == 0. {
            h / 2.
        } else if rect.flip_v {
            h
        } else {
            0.
        };
        let (start, end) = ((x, y), (w - x, h - y));
        for (key, tip, other) in [("headEnd", start, end), ("tailEnd", end, start)] {
            if line
                .and_then(|n| child(n, key))
                .and_then(|n| n.attribute("type"))
                == Some("arrow")
            {
                extra.push(arrow(&layer, tip, other, width)?);
            }
        }
        path(&mut layer, vec![point(start), point(end)], false);
    } else if preset == Some("plus") {
        // The arms are inset by a share of the shortest side, 25% unless the shape adjusts it.
        let adjustment = child(props, "prstGeom")
            .and_then(|geometry| child(child(geometry, "avLst")?, "gd"))
            .and_then(|guide| guide.attribute("fmla"));
        let share = match adjustment {
            None => 25_000.,
            Some(formula) => formula
                .strip_prefix("val ")
                .and_then(|value| value.parse::<f64>().ok())
                .ok_or("invalid shape adjustment")?,
        };
        let inset = w.min(h) * share.clamp(0., 50_000.) / 100_000.;
        let (right, bottom) = (w - inset, h - inset);
        let corners = [
            (inset, 0.),
            (right, 0.),
            (right, inset),
            (w, inset),
            (w, bottom),
            (right, bottom),
            (right, h),
            (inset, h),
            (inset, bottom),
            (0., bottom),
            (0., inset),
            (inset, inset),
        ];
        path(&mut layer, corners.map(point).to_vec(), true);
    } else {
        layer["shape"] = json!(match preset {
            Some("rect") => "rectangle",
            Some("ellipse") => "ellipse",
            Some("roundRect") => "rounded-rect",
            Some("triangle") => "triangle",
            Some("rtTriangle") => "right-triangle",
            Some("diamond") => "rhombus",
            _ => return Err("unsupported shape geometry"),
        });
    }
    extra.insert(0, layer);
    Ok(extra)
}

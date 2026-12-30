//! DrawingML shape outlines: the guide formulas and paths of custom and preset geometry.
use super::super::super::pptx_package::real;
use super::super::{child, is, FARTHEST};
use super::Node;
use serde_json::{json, Value};
use std::collections::HashMap;

/// The preset shapes of ECMA-376, one per line: name, adjustments, guides, text box and paths.
/// A path starts with its fill (`f` normal, `n` none, `d` and `e` darker, `l` and `m` lighter),
/// an `x` when it has no outline, and the size of its coordinates.
const PRESETS: &str = include_str!("../assets/pptx-preset-shapes.txt");
const DEGREE: f64 = 60_000.0;

/// Anchors of an outline in the coordinates of its shape and whether the outline is closed.
pub(super) type Outline = (Vec<Value>, bool);

pub(super) struct Part {
    pub filled: bool,
    /// How far the fill of this part moves to black (negative) or white.
    pub shade: f64,
    pub stroked: bool,
    pub outlines: Vec<Outline>,
}

pub(super) struct Geometry {
    pub parts: Vec<Part>,
    /// Left, top, right and bottom of the area for text.
    pub text: Option<[f64; 4]>,
}

struct Guides {
    width: f64,
    height: f64,
    values: HashMap<String, f64>,
}

impl Guides {
    fn value(&self, name: &str) -> Result<f64, &'static str> {
        if let Some(number) = real(name) {
            return Ok(number);
        }
        if let Some(value) = self.values.get(name) {
            return Ok(*value);
        }
        let (w, h) = (self.width, self.height);
        Ok(match name {
            "w" | "r" => w,
            "h" | "b" => h,
            "l" | "t" => 0.0,
            "hc" => w / 2.0,
            "vc" => h / 2.0,
            "ss" => w.min(h),
            "ls" => w.max(h),
            "cd2" => 180.0 * DEGREE,
            "cd4" => 90.0 * DEGREE,
            "cd8" => 45.0 * DEGREE,
            "3cd4" => 270.0 * DEGREE,
            "3cd8" => 135.0 * DEGREE,
            "5cd8" => 225.0 * DEGREE,
            "7cd8" => 315.0 * DEGREE,
            _ => {
                let (size, parts) = [("ssd", w.min(h)), ("wd", w), ("hd", h)]
                    .into_iter()
                    .find_map(|(prefix, size)| Some((size, name.strip_prefix(prefix)?)))
                    .ok_or("unknown shape guide")?;
                size / parts.parse::<f64>().map_err(|_| "unknown shape guide")?
            }
        })
    }

    fn formula(&self, formula: &str) -> Result<f64, &'static str> {
        let mut words = formula.split_whitespace();
        let operator = words.next().ok_or("empty shape formula")?;
        let arguments = words
            .map(|word| self.value(word))
            .collect::<Result<Vec<_>, _>>()?;
        let ratio = |value: f64, by: f64| if by == 0.0 { 0.0 } else { value / by };
        let radians = |angle: f64| (angle / DEGREE).to_radians();
        let value = match (operator, arguments.as_slice()) {
            ("val", [x]) => *x,
            ("*/", [x, y, z]) => ratio(x * y, *z),
            ("+-", [x, y, z]) => x + y - z,
            ("+/", [x, y, z]) => ratio(x + y, *z),
            ("?:", [x, y, z]) => {
                if *x > 0.0 {
                    *y
                } else {
                    *z
                }
            }
            ("abs", [x]) => x.abs(),
            ("sqrt", [x]) => x.max(0.0).sqrt(),
            ("min", [x, y]) => x.min(*y),
            ("max", [x, y]) => x.max(*y),
            ("mod", [x, y, z]) => (x * x + y * y + z * z).sqrt(),
            ("pin", [low, x, high]) => x.min(*high).max(*low),
            ("sin", [x, y]) => x * radians(*y).sin(),
            ("cos", [x, y]) => x * radians(*y).cos(),
            ("tan", [x, y]) => x * radians(*y).tan(),
            ("at2", [x, y]) => y.atan2(*x).to_degrees() * DEGREE,
            ("cat2", [x, y, z]) => x * z.atan2(*y).cos(),
            ("sat2", [x, y, z]) => x * z.atan2(*y).sin(),
            _ => return Err("unsupported shape formula"),
        };
        value
            .is_finite()
            .then_some(value)
            .ok_or("invalid shape formula")
    }

    fn define(&mut self, name: &str, formula: &str) -> Result<(), &'static str> {
        let value = self.formula(formula)?;
        self.values.insert(name.to_string(), value);
        Ok(())
    }
}

/// `size` is the shape in pixels and `scale` the pixels per EMU.
pub(super) fn read(
    properties: Node,
    size: (f64, f64),
    scale: f64,
) -> Result<Geometry, &'static str> {
    let mut guides = Guides {
        width: size.0 / scale,
        height: size.1 / scale,
        values: HashMap::new(),
    };
    if let Some(custom) = child(properties, "custGeom") {
        for list in ["avLst", "gdLst"] {
            define_all(&mut guides, child(custom, list))?;
        }
        let text = match child(custom, "rect") {
            None => None,
            Some(rect) => {
                let side = |name| guides.value(rect.attribute(name).unwrap_or(name));
                Some([side("l")?, side("t")?, side("r")?, side("b")?].map(|side| side * scale))
            }
        };
        let mut parts = Vec::new();
        for path in child(custom, "pathLst")
            .into_iter()
            .flat_map(|list| list.children().filter(|node| is(node, "path")))
        {
            let mut commands = Vec::new();
            for command in path.children().filter(Node::is_element) {
                let mut numbers = Vec::new();
                if is(&command, "arcTo") {
                    for name in ["wR", "hR", "stAng", "swAng"] {
                        let value = command.attribute(name).ok_or("incomplete arc")?;
                        numbers.push(guides.value(value)?);
                    }
                }
                for point in command.children().filter(Node::is_element) {
                    for name in ["x", "y"] {
                        let value = point.attribute(name).ok_or("incomplete path point")?;
                        numbers.push(guides.value(value)?);
                    }
                }
                let name = match command.tag_name().name() {
                    "moveTo" => 'M',
                    "lnTo" => 'L',
                    "cubicBezTo" => 'C',
                    "quadBezTo" => 'Q',
                    "arcTo" => 'A',
                    "close" => 'Z',
                    _ => return Err("unsupported freeform path command"),
                };
                commands.push((name, numbers));
            }
            let units = |name, size: f64| match path.attribute(name).and_then(real) {
                Some(units) if units > 0.0 => size / units,
                _ => scale,
            };
            let fill = match path.attribute("fill") {
                Some("none") => 'n',
                Some("darken") => 'd',
                Some("darkenLess") => 'e',
                Some("lighten") => 'l',
                Some("lightenLess") => 'm',
                _ => 'f',
            };
            let stroked = !matches!(path.attribute("stroke"), Some("0" | "false"));
            let scale = (units("w", size.0), units("h", size.1));
            parts.push(part(fill, stroked, &commands, scale)?);
        }
        return Ok(Geometry { parts, text });
    }
    let preset = child(properties, "prstGeom").ok_or("missing shape geometry")?;
    let name = preset.attribute("prst").ok_or("missing shape geometry")?;
    let fields = PRESETS
        .lines()
        .map(|line| line.split('|').collect::<Vec<_>>())
        .find(|fields| fields[0] == name)
        .ok_or("unknown shape geometry")?;
    let [_, adjustments, formulas, text, paths] = fields[..] else {
        return Err("unknown shape geometry");
    };
    let defaults = adjustments.split_whitespace().collect::<Vec<_>>();
    for (index, pair) in defaults.as_chunks::<2>().0.iter().enumerate() {
        let own = child(preset, "avLst")
            .into_iter()
            .flat_map(|list| list.children())
            .find(|guide| guide.attribute("name") == Some(pair[0]))
            .and_then(|guide| guide.attribute("fmla"));
        let default = format!("val {}", pair[1]);
        guides.define(&format!("a{index}"), own.unwrap_or(&default))?;
    }
    for (index, formula) in formulas
        .split(';')
        .filter(|text| !text.is_empty())
        .enumerate()
    {
        guides.define(&format!("g{index}"), formula)?;
    }
    let sides = text
        .split_whitespace()
        .map(|side| Ok(guides.value(side)? * scale))
        .collect::<Result<Vec<_>, &'static str>>()?;
    let parts = paths
        .split(';')
        .map(|path| {
            let mut words = path.split_whitespace();
            let look = words.next().ok_or("empty shape path")?;
            let units = |word: Option<&str>, size: f64| match word.and_then(real) {
                Some(units) if units > 0.0 => size / units,
                _ => scale,
            };
            let scale = (units(words.next(), size.0), units(words.next(), size.1));
            let mut commands: Vec<(char, Vec<f64>)> = Vec::new();
            for word in words {
                match word.chars().next() {
                    Some(name) if name.is_ascii_uppercase() => commands.push((name, Vec::new())),
                    _ => commands
                        .last_mut()
                        .ok_or("invalid shape path")?
                        .1
                        .push(guides.value(word)?),
                }
            }
            part(
                look.chars().next().unwrap_or('f'),
                !look.ends_with('x'),
                &commands,
                scale,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Geometry {
        parts,
        text: sides.try_into().ok(),
    })
}

fn define_all(guides: &mut Guides, list: Option<Node>) -> Result<(), &'static str> {
    for guide in list
        .into_iter()
        .flat_map(|list| list.children().filter(Node::is_element))
    {
        let name = guide.attribute("name").ok_or("unnamed shape guide")?;
        guides.define(name, guide.attribute("fmla").ok_or("empty shape formula")?)?;
    }
    Ok(())
}

fn anchor((x, y): (f64, f64)) -> Value {
    json!({"x": x, "y": y, "q0": {"x": x, "y": y}, "q1": {"x": x, "y": y}, "curved": false})
}

fn part(
    fill: char,
    stroked: bool,
    commands: &[(char, Vec<f64>)],
    scale: (f64, f64),
) -> Result<Part, &'static str> {
    let mut outlines: Vec<Outline> = Vec::new();
    let mut points: Vec<Value> = Vec::new();
    let mut current = (0.0, 0.0);
    let mut start = (0.0, 0.0);
    let finish = |points: &mut Vec<Value>, outlines: &mut Vec<Outline>, closed: bool| {
        let points = std::mem::take(points);
        if points.len() > 1 {
            outlines.push((points, closed));
        }
    };
    let curve = |points: &mut Vec<Value>, from, a: (f64, f64), b: (f64, f64), to| {
        if points.is_empty() {
            points.push(anchor(from));
        }
        if let Some(last) = points.last_mut() {
            last["q1"] = json!({"x": a.0, "y": a.1});
            last["curved"] = json!(true);
        }
        let mut end = anchor(to);
        end["q0"] = json!({"x": b.0, "y": b.1});
        end["curved"] = json!(true);
        points.push(end);
    };
    for (name, numbers) in commands {
        let at = |index: usize| -> Result<(f64, f64), &'static str> {
            match numbers.get(index * 2..index * 2 + 2) {
                Some([x, y]) => {
                    let point = (x * scale.0, y * scale.1);
                    // Also false for a position that is not a number.
                    let near = point.0.abs() <= FARTHEST && point.1.abs() <= FARTHEST;
                    near.then_some(point).ok_or("a point far outside the shape")
                }
                _ => Err("incomplete path"),
            }
        };
        match name {
            'M' => {
                finish(&mut points, &mut outlines, false);
                current = at(0)?;
                start = current;
                points.push(anchor(current));
            }
            'L' => {
                if points.is_empty() {
                    points.push(anchor(current));
                }
                current = at(0)?;
                points.push(anchor(current));
            }
            'C' => {
                curve(&mut points, current, at(0)?, at(1)?, at(2)?);
                current = at(2)?;
            }
            'Q' => {
                let (middle, end) = (at(0)?, at(1)?);
                let toward = |from: (f64, f64)| {
                    (
                        from.0 + (middle.0 - from.0) * 2.0 / 3.0,
                        from.1 + (middle.1 - from.1) * 2.0 / 3.0,
                    )
                };
                curve(&mut points, current, toward(current), toward(end), end);
                current = end;
            }
            'A' => {
                let radius = at(0)?;
                let [wide, high, from, sweep] = numbers[..] else {
                    return Err("incomplete arc");
                };
                // Angles are measured on the ellipse before scaling; the curve needs its own parameter.
                let parameter = |angle: f64| {
                    let angle = (angle / DEGREE).to_radians();
                    let drawn = (wide * angle.sin()).atan2(high * angle.cos());
                    let turn = std::f64::consts::TAU;
                    let shift = drawn - angle;
                    angle + shift - turn * (shift / turn).round()
                };
                let sweep = sweep.clamp(-360.0 * DEGREE, 360.0 * DEGREE);
                let (first, last) = (parameter(from), parameter(from + sweep));
                let center = (
                    current.0 - radius.0 * first.cos(),
                    current.1 - radius.1 * first.sin(),
                );
                let steps = ((last - first).abs() / std::f64::consts::FRAC_PI_2)
                    .ceil()
                    .max(1.0);
                let step = (last - first) / steps;
                let handle = 4.0 / 3.0 * (step / 4.0).tan();
                for index in 0..steps as usize {
                    let begin = first + step * index as f64;
                    let point =
                        |t: f64| (center.0 + radius.0 * t.cos(), center.1 + radius.1 * t.sin());
                    let (from, to) = (point(begin), point(begin + step));
                    let (s0, c0) = begin.sin_cos();
                    let (s1, c1) = (begin + step).sin_cos();
                    curve(
                        &mut points,
                        current,
                        (
                            from.0 - handle * radius.0 * s0,
                            from.1 + handle * radius.1 * c0,
                        ),
                        (to.0 + handle * radius.0 * s1, to.1 - handle * radius.1 * c1),
                        to,
                    );
                    current = to;
                }
            }
            _ => {
                finish(&mut points, &mut outlines, true);
                current = start;
            }
        }
    }
    finish(&mut points, &mut outlines, false);
    Ok(Part {
        filled: fill != 'n',
        shade: match fill {
            'd' => -0.4,
            'e' => -0.2,
            'l' => 0.4,
            'm' => 0.2,
            _ => 0.0,
        },
        stroked,
        outlines,
    })
}

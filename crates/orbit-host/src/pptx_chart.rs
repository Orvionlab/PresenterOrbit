//! Charts as one vector picture, drawn from the values that the presentation stores with them.
use super::super::pptx_package::{children, real};
use super::super::pptx_text::plain_text;
use super::shapes::{extend, place};
use super::{child, is, number, paint, parse, source_fields, Node, Rect, Walker};
use serde_json::json;
use std::fmt::Write;

const EMU_PER_POINT: f64 = 12_700.0;

fn value<'a>(node: Option<Node<'a, 'a>>, name: &str) -> Option<&'a str> {
    child(node?, name)?.attribute("val")
}

fn on(node: Option<Node>, name: &str) -> bool {
    node.and_then(|node| child(node, name))
        .is_some_and(|node| !matches!(node.attribute("val"), Some("0" | "false")))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bar,
    Line,
    Area,
    Pie,
    Scatter,
    Radar,
}

struct Series<'n> {
    node: Node<'n, 'n>,
    name: String,
    color: String,
    values: Vec<Option<f64>>,
    /// Horizontal values of a scatter chart.
    across: Vec<Option<f64>>,
    sizes: Vec<Option<f64>>,
    format: String,
}

struct Plot<'n> {
    node: Node<'n, 'n>,
    kind: Kind,
    series: Vec<Series<'n>>,
    /// The value axis, and the category or horizontal value axis.
    axis: Option<Node<'n, 'n>>,
    base: Option<Node<'n, 'n>>,
    stacked: bool,
    percent: bool,
}

#[derive(Clone, Copy)]
struct Area {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Area {
    fn width(&self) -> f64 {
        self.right - self.left
    }

    fn height(&self) -> f64 {
        self.bottom - self.top
    }
}

#[derive(Clone)]
struct Font {
    size: f64,
    color: String,
    bold: bool,
}

/// Cached points of a value or category reference, by their index.
fn points(data: Option<Node>) -> (Vec<Option<String>>, String) {
    let Some(cache) = data.and_then(|data| {
        data.descendants().find(|node| {
            matches!(
                node.tag_name().name(),
                "numCache" | "strCache" | "numLit" | "strLit" | "lvl"
            )
        })
    }) else {
        return Default::default();
    };
    let format = child(cache, "formatCode")
        .and_then(|node| node.text())
        .unwrap_or("General")
        .to_string();
    let mut found = Vec::new();
    for point in children(cache, "pt") {
        let index = number(Some(point), "idx").unwrap_or(0.0) as usize;
        if index >= 100_000 {
            continue;
        }
        if found.len() <= index {
            found.resize(index + 1, None);
        }
        found[index] = child(point, "v")
            .and_then(|node| node.text())
            .map(str::to_string);
    }
    (found, format)
}

fn numbers(data: Option<Node>) -> (Vec<Option<f64>>, String) {
    let (points, format) = points(data);
    let numbers = points.iter().map(|point| real(point.as_ref()?)).collect();
    (numbers, format)
}

/// A number the way a spreadsheet format shows it: its unit, decimals, grouping and percentage.
fn formatted(number: f64, format: &str) -> String {
    let format = format.split(';').next().unwrap_or(format);
    if format.eq_ignore_ascii_case("general") || format.is_empty() {
        let rounded = (number * 1e6).round() / 1e6;
        return format!("{rounded}");
    }
    let (mut before, mut after, mut digits) = (String::new(), String::new(), String::new());
    let mut characters = format.chars();
    while let Some(character) = characters.next() {
        let literal = match character {
            '0' | '#' | '.' | ',' | '?' => {
                digits.push(character);
                continue;
            }
            '"' => characters.by_ref().take_while(|c| *c != '"').collect(),
            '[' => {
                let code = characters
                    .by_ref()
                    .take_while(|c| *c != ']')
                    .collect::<String>();
                code.strip_prefix('$')
                    .map(|code| code.split('-').next().unwrap_or_default().to_string())
                    .unwrap_or_default()
            }
            '\\' => characters.next().map(String::from).unwrap_or_default(),
            '_' | '*' => {
                characters.next();
                continue;
            }
            character => character.to_string(),
        };
        if digits.is_empty() {
            before.push_str(&literal);
        } else {
            after.push_str(&literal);
        }
    }
    let percent = before.contains('%') || after.contains('%');
    let shown = if percent { number * 100.0 } else { number };
    let decimals = digits.split_once('.').map_or(0, |(_, part)| {
        part.chars().filter(|c| matches!(c, '0' | '#')).count()
    });
    let text = format!("{:.decimals$}", shown.abs());
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if digits.contains(',') && index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if shown < 0.0 { "-" } else { "" };
    let point = if part.is_empty() { "" } else { "." };
    format!("{sign}{before}{grouped}{point}{part}{after}")
}

/// A category that is a day number, written as its date.
fn dated(number: f64, format: &str) -> Option<String> {
    let lower = format.to_ascii_lowercase();
    if !(lower.contains('y') || lower.contains("mm") || lower.contains('d')) {
        return None;
    }
    let date = chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?
        .checked_add_signed(chrono::Duration::try_days(number as i64)?)?;
    let mut pattern = lower.split(';').next()?.replace(['\\', '"'], "");
    if let Some(end) = pattern.find(']') {
        pattern.drain(..=end);
    }
    for (from, to) in [
        ("yyyy", "\u{1}Y"),
        ("yy", "\u{1}y"),
        ("mmmm", "\u{1}B"),
        ("mmm", "\u{1}b"),
        ("mm", "\u{1}\u{2}"),
        ("m", "\u{1}-\u{2}"),
        ("dddd", "\u{1}A"),
        ("ddd", "\u{1}a"),
        ("dd", "\u{1}\u{3}"),
    ] {
        pattern = pattern.replace(from, to);
    }
    // A single day follows an unwritten one, so it comes after the marked ones.
    let pattern = pattern
        .replace('d', "\u{1}-\u{3}")
        .replace('%', "%%")
        .replace('\u{1}', "%")
        .replace('\u{2}', "m")
        .replace('\u{3}', "d");
    let mut text = String::new();
    write!(text, "{}", date.format(&pattern)).ok()?;
    Some(text)
}

/// Lowest, highest and step of an axis.
type AxisRange = (f64, f64, f64);

/// The range of an axis for values from `low` to `high`.
fn axis_range(axis: Option<Node>, low: f64, high: f64, percent: bool) -> AxisRange {
    let scaling = axis.and_then(|axis| child(axis, "scaling"));
    let set = |name: &str| value(scaling, name).and_then(real);
    let mut low = low;
    let mut high = high;
    if percent {
        (low, high) = (low.min(0.0), high.max(0.0));
    } else if low >= 0.0 && (high - low) > high / 6.0 {
        low = 0.0;
    } else if high <= 0.0 && (high - low) > -low / 6.0 {
        high = 0.0;
    }
    if high <= low {
        high = low + 1.0;
    }
    let (from, to) = (set("min").unwrap_or(low), set("max").unwrap_or(high));
    let step = value(axis, "majorUnit")
        .and_then(real)
        .filter(|step| *step > 0.0)
        .unwrap_or_else(|| {
            let rough = (to - from).abs().max(f64::MIN_POSITIVE) / 6.0;
            let power = 10f64.powf(rough.log10().floor());
            let nice = [1.0, 2.0, 5.0, 10.0]
                .into_iter()
                .find(|nice| nice * power >= rough)
                .unwrap_or(10.0);
            nice * power
        });
    // The highest value stays a little below the top of the axis.
    let room = |value: f64| value + if percent { 0.0 } else { (high - low) * 0.05 };
    let top = set("max").unwrap_or_else(|| {
        if high == 0.0 {
            0.0
        } else {
            (room(high) / step - 1e-9).ceil() * step
        }
    });
    let bottom = set("min").unwrap_or_else(|| (low / step + 1e-9).floor() * step);
    let step = if (top - bottom) / step > 100.0 {
        (top - bottom) / 10.0
    } else {
        step
    };
    (bottom, if top > bottom { top } else { bottom + step }, step)
}

fn ticks((low, high, step): AxisRange) -> impl Iterator<Item = f64> {
    let count = ((high - low) / step + 1e-6).floor() as usize;
    (0..=count.min(200)).map(move |index| low + step * index as f64)
}

struct Drawing {
    svg: String,
    family: String,
}

fn escaped(text: &str) -> String {
    let mut safe = String::new();
    for character in text.chars() {
        match character {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            c if c.is_control() => safe.push(' '),
            c => safe.push(c),
        }
    }
    safe
}

/// SVG paint attributes of a colour with transparency.
fn ink(attribute: &str, color: &str) -> String {
    let (solid, alpha) = color.split_at(color.len().min(7));
    let opacity = u8::from_str_radix(alpha, 16).map_or(1.0, |alpha| f64::from(alpha) / 255.0);
    format!("{attribute}=\"{solid}\" {attribute}-opacity=\"{opacity:.3}\"")
}

impl Drawing {
    fn add(&mut self, element: &str) {
        self.svg.push_str(element);
        self.svg.push('\n');
    }

    /// `anchor` is `start`, `middle` or `end`; `y` is the middle of the line.
    fn text(&mut self, (x, y): (f64, f64), anchor: &str, font: &Font, turn: f64, text: &str) {
        let family = escaped(&self.family);
        let weight = if font.bold { "bold" } else { "normal" };
        let turn = if turn == 0.0 {
            String::new()
        } else {
            format!(" transform=\"rotate({turn} {x:.1} {y:.1})\"")
        };
        self.add(&format!(
            "<text x=\"{x:.1}\" y=\"{:.1}\" text-anchor=\"{anchor}\" font-family=\"'{family}', sans-serif\" font-size=\"{:.1}\" font-weight=\"{weight}\" {}{turn}>{}</text>",
            y + font.size * 0.35,
            font.size,
            ink("fill", &font.color),
            escaped(text)
        ));
    }

    fn line(&mut self, from: (f64, f64), to: (f64, f64), (color, width): &(String, f64)) {
        self.add(&format!(
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke-width=\"{width:.1}\" {}/>",
            from.0,
            from.1,
            to.0,
            to.1,
            ink("stroke", color)
        ));
    }

    fn rect(&mut self, area: Area, paint: &str) {
        let (x, w) = (area.left.min(area.right), area.width().abs());
        let (y, h) = (area.top.min(area.bottom), area.height().abs());
        self.add(&format!(
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" {paint}/>"
        ));
    }

    fn path(&mut self, points: &[(f64, f64)], smooth: bool, closed: bool, paint: &str) {
        let Some(first) = points.first() else { return };
        let mut data = format!("M{:.1} {:.1}", first.0, first.1);
        for index in 1..points.len() {
            let (from, to) = (points[index - 1], points[index]);
            if smooth {
                let before = points[index.saturating_sub(2)];
                let after = points[(index + 1).min(points.len() - 1)];
                let _ = write!(
                    data,
                    "C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1}",
                    from.0 + (to.0 - before.0) / 6.0,
                    from.1 + (to.1 - before.1) / 6.0,
                    to.0 - (after.0 - from.0) / 6.0,
                    to.1 - (after.1 - from.1) / 6.0,
                    to.0,
                    to.1
                );
            } else {
                let _ = write!(data, "L{:.1} {:.1}", to.0, to.1);
            }
        }
        if closed {
            data.push('Z');
        }
        self.add(&format!("<path d=\"{data}\" {paint}/>"));
    }
}

/// Rough width of a text; it only divides the room between the parts of a chart.
fn width(text: &str, size: f64) -> f64 {
    text.chars().count() as f64 * size * 0.52
}

impl Walker<'_, '_> {
    pub(super) fn chart(&mut self, name: &str, part: &str, rect: &Rect) -> Result<(), String> {
        let text = self.package.text(part)?;
        let document = parse(&text)?;
        let svg = self.draw(name, document.root_element(), rect)?;
        let key = format!("chart {part} {} {}", rect.w, rect.h);
        let path = self.media.store(key, "svg", svg.as_bytes())?;
        let mut layer = json!({
            "name": name, "type": "Media", "role": "custom", "mediaTitle": name,
        });
        extend(&mut layer, &source_fields(&path, "image"));
        place(&mut layer, rect);
        self.push(layer);
        Ok(())
    }

    /// Colour and width of the outline of `owner`; `None` for no outline.
    fn chart_line(
        &self,
        owner: Option<Node>,
        default: Option<(&str, f64)>,
    ) -> Option<(String, f64)> {
        let line = owner
            .and_then(|node| child(node, "spPr"))
            .and_then(|node| child(node, "ln"));
        let scale = self.deck.scale;
        let size = number(line, "w")
            .or(default.map(|(_, width)| width * EMU_PER_POINT))
            .unwrap_or(9525.0);
        let color = match line.and_then(paint::fill_child) {
            Some(fill) if is(&fill, "noFill") => return None,
            Some(fill) => self.theme.color(fill, None),
            None => None,
        };
        let color = color.or(default.map(|(color, _)| color.to_string()))?;
        Some((color, (size * scale).max(1.0)))
    }

    fn chart_fill(&self, owner: Option<Node>) -> Option<Option<String>> {
        let fill = paint::fill_child(child(owner?, "spPr")?)?;
        Some(match fill.tag_name().name() {
            "noFill" => None,
            "gradFill" => {
                let stops = paint::stops(fill, self.theme, None);
                stops.get(stops.len() / 2).map(|(_, color)| color.clone())
            }
            "pattFill" => child(fill, "fgClr").and_then(|node| self.theme.color(node, None)),
            _ => self.theme.color(fill, None),
        })
    }

    fn chart_font(&self, owner: Option<Node>, default: &Font) -> Font {
        let mut font = default.clone();
        let Some(properties) = owner.and_then(|owner| {
            owner.descendants().find(|node| {
                matches!(node.tag_name().name(), "defRPr" | "rPr")
                    && (node.has_attribute("sz") || node.children().any(|node| node.is_element()))
            })
        }) else {
            return font;
        };
        if let Some(size) = number(Some(properties), "sz") {
            font.size = size / 100.0 * EMU_PER_POINT * self.deck.scale;
        }
        if let Some(bold) = properties.attribute("b") {
            font.bold = matches!(bold, "1" | "true");
        }
        if let Some(color) =
            child(properties, "solidFill").and_then(|fill| self.theme.color(fill, None))
        {
            font.color = color;
        }
        font
    }

    fn accent(&self, index: usize) -> String {
        let color = self
            .theme
            .named(&format!("accent{}", index % 6 + 1))
            .unwrap_or_else(|| "#4472C4".into());
        // PowerPoint repeats its six colours in other shades.
        match index / 6 % 3 {
            0 => color,
            1 => super::shaded(&color, -0.4),
            _ => super::shaded(&color, 0.4),
        }
    }

    fn series<'n>(&self, node: Node<'n, 'n>, kind: Kind) -> Series<'n> {
        let index = number(child(node, "idx"), "val").unwrap_or(0.0) as usize;
        let own = if kind == Kind::Line || kind == Kind::Scatter || kind == Kind::Radar {
            self.chart_line(Some(node), None).map(|(color, _)| color)
        } else {
            None
        };
        let marker = child(node, "marker");
        let color = own
            .or_else(|| self.chart_fill(Some(node)).flatten())
            .or_else(|| self.chart_fill(marker).flatten())
            .unwrap_or_else(|| self.accent(index));
        let (values, format) = numbers(child(node, "val").or_else(|| child(node, "yVal")));
        let title = child(node, "tx");
        let name = points(title)
            .0
            .into_iter()
            .flatten()
            .next()
            .or_else(|| Some(child(title?, "v")?.text()?.to_string()));
        Series {
            node,
            name: name.unwrap_or_else(|| format!("Series{}", index + 1)),
            color,
            values,
            across: numbers(child(node, "xVal")).0,
            sizes: numbers(child(node, "bubbleSize")).0,
            format,
        }
    }

    fn draw(&mut self, name: &str, space: Node, rect: &Rect) -> Result<String, String> {
        let chart = child(space, "chart").ok_or("its data is missing")?;
        let area = child(chart, "plotArea").ok_or("its data is missing")?;
        let axes = area
            .children()
            .filter(|node| node.is_element() && node.tag_name().name().ends_with("Ax"))
            .collect::<Vec<_>>();
        let mut plots = Vec::new();
        for node in area.children().filter(Node::is_element) {
            let tag = node.tag_name().name();
            let kind = match tag {
                "barChart" | "bar3DChart" => Kind::Bar,
                "lineChart" | "line3DChart" => Kind::Line,
                "areaChart" | "area3DChart" => Kind::Area,
                "pieChart" | "pie3DChart" | "doughnutChart" | "ofPieChart" => Kind::Pie,
                "scatterChart" | "bubbleChart" => Kind::Scatter,
                "radarChart" => Kind::Radar,
                other if other.ends_with("Chart") => {
                    return Err(format!("Orbit cannot draw a {other}"));
                }
                _ => continue,
            };
            if tag.contains("3D") || tag == "ofPieChart" {
                self.lose(format!("chart {name} is drawn as a simple flat chart"));
            }
            let ids = children(node, "axId")
                .filter_map(|id| id.attribute("val"))
                .collect::<Vec<_>>();
            let own = axes
                .iter()
                .filter(|axis| value(Some(**axis), "axId").is_some_and(|id| ids.contains(&id)))
                .copied()
                .collect::<Vec<_>>();
            let vertical = |axis: &Node| matches!(value(Some(*axis), "axPos"), Some("l" | "r"));
            let (axis, base) = if kind == Kind::Scatter {
                (
                    own.iter().find(|axis| vertical(axis)).copied(),
                    own.iter().find(|axis| !vertical(axis)).copied(),
                )
            } else {
                (
                    own.iter().find(|axis| is(axis, "valAx")).copied(),
                    own.iter().find(|axis| !is(axis, "valAx")).copied(),
                )
            };
            let grouping = value(Some(node), "grouping").unwrap_or_default();
            plots.push(Plot {
                node,
                kind,
                series: children(node, "ser")
                    .map(|node| self.series(node, kind))
                    .collect(),
                axis,
                base,
                stacked: matches!(grouping, "stacked" | "percentStacked"),
                percent: grouping == "percentStacked",
            });
        }
        plots.retain(|plot| {
            plot.series
                .iter()
                .any(|s| s.values.iter().any(Option::is_some))
        });
        let Some(first) = plots.first() else {
            return Err("its data is not stored in the presentation".into());
        };
        // Categories come from the first series that has them.
        let (labels, format) = plots
            .iter()
            .flat_map(|plot| &plot.series)
            .map(|series| points(child(series.node, "cat")))
            .find(|(labels, _)| !labels.is_empty())
            .unwrap_or_default();
        let count = plots
            .iter()
            .flat_map(|plot| &plot.series)
            .map(|series| series.values.len())
            .max()
            .unwrap_or(0)
            .max(labels.len());
        let categories = (0..count)
            .map(|index| match labels.get(index).and_then(Option::as_ref) {
                Some(label) => real(label)
                    .and_then(|number| dated(number, &format))
                    .unwrap_or_else(|| label.clone()),
                None if labels.is_empty() => (index + 1).to_string(),
                None => String::new(),
            })
            .collect::<Vec<_>>();
        let base = Font {
            size: 18.0 * EMU_PER_POINT * self.deck.scale,
            color: self.theme.named("tx1").unwrap_or_else(|| "#000000".into()),
            bold: false,
        };
        let base = self.chart_font(child(space, "txPr"), &base);
        let mut drawing = Drawing {
            svg: String::new(),
            family: self.theme.font("+mn-lt"),
        };
        let all = Area {
            left: 0.0,
            top: 0.0,
            right: rect.w,
            bottom: rect.h,
        };
        drawing.add(&format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{0:.0}\" height=\"{1:.0}\" viewBox=\"0 0 {0:.1} {1:.1}\">",
            rect.w.max(1.0), rect.h.max(1.0)
        ));
        if let Some(Some(color)) = self.chart_fill(Some(space)) {
            drawing.rect(all, &ink("fill", &color));
        }
        if let Some((color, width)) =
            child(space, "spPr").and_then(|_| self.chart_line(Some(space), None))
        {
            let paint = format!(
                "fill=\"none\" stroke-width=\"{width:.1}\" {}",
                ink("stroke", &color)
            );
            drawing.rect(all, &paint);
        }
        let gap = base.size * 0.6;
        let mut room = Area {
            left: gap,
            top: gap,
            right: rect.w - gap,
            bottom: rect.h - gap,
        };
        let title = match child(chart, "title") {
            Some(title) => {
                let own = title
                    .descendants()
                    .find(|node| is(node, "rich"))
                    .map(plain_text)
                    .or_else(|| points(Some(title)).0.into_iter().flatten().next());
                let default = Font {
                    size: base.size * 1.2,
                    ..base.clone()
                };
                let text =
                    own.or_else(|| (first.series.len() == 1).then(|| first.series[0].name.clone()));
                text.map(|text| {
                    (
                        text,
                        self.chart_font(Some(title), &default),
                        on(Some(title), "overlay"),
                    )
                })
            }
            None => None,
        };
        if let Some((text, font, overlay)) = title {
            let middle = rect.w / 2.0;
            for (index, line) in text.lines().enumerate() {
                let y = gap + font.size * (0.6 + 1.2 * index as f64);
                drawing.text((middle, y), "middle", &font, 0.0, line);
            }
            if !overlay {
                room.top += font.size * (1.2 * text.lines().count() as f64 + 0.6);
            }
        }
        self.legend(&mut drawing, chart, &plots, &categories, &base, &mut room);
        let layout = child(area, "layout").and_then(|node| child(node, "manualLayout"));
        let share = |name: &str| value(layout, name).and_then(real);
        let manual = share("x").zip(share("y")).zip(share("w").zip(share("h")));
        let inner = value(layout, "layoutTarget") == Some("inner");
        if let Some(((x, y), (w, h))) = manual {
            room = Area {
                left: x * rect.w,
                top: y * rect.h,
                right: (x + w) * rect.w,
                bottom: (y + h) * rect.h,
            };
        }
        if room.width() < 4.0 || room.height() < 4.0 {
            return Err("it is too small to draw".into());
        }
        match first.kind {
            Kind::Pie => self.pie(&mut drawing, first, &categories, &base, room),
            Kind::Radar => self.radar(&mut drawing, first, &categories, &base, room),
            _ => self.grid(
                &mut drawing,
                &plots,
                &categories,
                &base,
                room,
                manual.is_some() && inner,
            ),
        }
        drawing.add("</svg>");
        Ok(drawing.svg)
    }

    fn point_color(&self, plot: &Plot, series: &Series, index: usize) -> String {
        let own = children(series.node, "dPt")
            .find(|point| number(child(*point, "idx"), "val") == Some(index as f64));
        if let Some(Some(color)) = self.chart_fill(own) {
            return color;
        }
        let varies = on(Some(plot.node), "varyColors")
            && (plot.kind == Kind::Pie || plot.series.len() == 1 && plot.kind == Kind::Bar);
        if varies && self.chart_fill(Some(series.node)).is_none() {
            self.accent(index)
        } else {
            series.color.clone()
        }
    }

    fn legend(
        &self,
        drawing: &mut Drawing,
        chart: Node,
        plots: &[Plot],
        categories: &[String],
        base: &Font,
        room: &mut Area,
    ) {
        let Some(legend) = child(chart, "legend") else {
            return;
        };
        let font = self.chart_font(child(legend, "txPr"), base);
        let hidden = children(legend, "legendEntry")
            .filter(|entry| on(Some(*entry), "delete"))
            .filter_map(|entry| number(child(entry, "idx"), "val"))
            .collect::<Vec<_>>();
        let mut entries = Vec::new();
        for plot in plots {
            if plot.kind == Kind::Pie {
                let Some(series) = plot.series.first() else {
                    continue;
                };
                for (index, category) in categories.iter().enumerate() {
                    entries.push((category.clone(), self.point_color(plot, series, index)));
                }
            } else {
                for series in &plot.series {
                    entries.push((series.name.clone(), series.color.clone()));
                }
            }
        }
        let entries = entries
            .into_iter()
            .enumerate()
            .filter(|(index, _)| !hidden.contains(&(*index as f64)))
            .map(|(_, entry)| entry)
            .collect::<Vec<_>>();
        let position = value(Some(legend), "legendPos").unwrap_or("r");
        let swatch = font.size * 0.6;
        let line = font.size * 1.5;
        let mut draw = |x: f64, y: f64, (text, color): &(String, String)| {
            let square = Area {
                left: x,
                top: y - swatch / 2.0,
                right: x + swatch,
                bottom: y + swatch / 2.0,
            };
            drawing.rect(square, &ink("fill", color));
            drawing.text((x + swatch * 1.6, y), "start", &font, 0.0, text);
        };
        let size = |text: &str| swatch * 1.6 + width(text, font.size) + font.size;
        if matches!(position, "t" | "b") {
            let mut rows: Vec<(f64, Vec<usize>)> = vec![(0.0, Vec::new())];
            for (index, (text, _)) in entries.iter().enumerate() {
                let needed = size(text);
                let full = rows
                    .last()
                    .is_some_and(|(used, row)| !row.is_empty() && used + needed > room.width());
                if full {
                    rows.push((0.0, Vec::new()));
                }
                if let Some((used, row)) = rows.last_mut() {
                    *used += needed;
                    row.push(index);
                }
            }
            let height = line * rows.len() as f64;
            let top = if position == "t" {
                room.top
            } else {
                room.bottom - height
            };
            for (row, (used, indexes)) in rows.iter().enumerate() {
                let mut x = (room.left + room.right - used) / 2.0;
                for index in indexes {
                    draw(x, top + line * (row as f64 + 0.5), &entries[*index]);
                    x += size(&entries[*index].0);
                }
            }
            if position == "t" {
                room.top += height + font.size * 0.4;
            } else {
                room.bottom -= height + font.size * 0.4;
            }
        } else {
            let needed = entries
                .iter()
                .map(|(text, _)| size(text))
                .fold(0.0, f64::max)
                .min(room.width() * 0.5);
            let x = if position == "l" {
                room.left
            } else {
                room.right - needed
            };
            let top = (room.top + room.bottom - line * entries.len() as f64) / 2.0;
            for (index, entry) in entries.iter().enumerate() {
                draw(x, top + line * (index as f64 + 0.5), entry);
            }
            if position == "l" {
                room.left += needed + font.size * 0.5;
            } else {
                room.right -= needed + font.size * 0.5;
            }
        }
    }

    /// The label of a point: its category, series, value and share as the chart asks.
    fn label(
        &self,
        plot: &Plot,
        series: &Series,
        index: usize,
        categories: &[String],
        base: &Font,
    ) -> Option<(String, Font)> {
        let labels = child(series.node, "dLbls").or_else(|| child(plot.node, "dLbls"))?;
        let own = children(labels, "dLbl")
            .find(|label| number(child(*label, "idx"), "val") == Some(index as f64));
        let settings = own.unwrap_or(labels);
        if on(Some(settings), "delete") {
            return None;
        }
        let font = self.chart_font(child(labels, "txPr"), base);
        let font = self.chart_font(own.and_then(|own| child(own, "txPr")), &font);
        if let Some(text) = own
            .and_then(|own| own.descendants().find(|node| is(node, "rich")))
            .map(plain_text)
            .filter(|text| !text.is_empty())
        {
            return Some((text.replace('\n', " "), font));
        }
        let number = series.values.get(index).copied().flatten()?;
        let format = child(settings, "numFmt")
            .or_else(|| child(labels, "numFmt"))
            .filter(|format| format.attribute("sourceLinked") != Some("1"))
            .and_then(|format| format.attribute("formatCode"));
        let mut parts = Vec::new();
        if on(Some(settings), "showSerName") {
            parts.push(series.name.clone());
        }
        if on(Some(settings), "showCatName") {
            parts.extend(categories.get(index).cloned());
        }
        if on(Some(settings), "showVal") {
            parts.push(formatted(number, format.unwrap_or(&series.format)));
        }
        if on(Some(settings), "showPercent") {
            let total = series.values.iter().flatten().map(|v| v.abs()).sum::<f64>();
            let share = if total > 0.0 {
                number.abs() / total
            } else {
                0.0
            };
            let format = format.filter(|format| format.contains('%')).unwrap_or("0%");
            parts.push(formatted(share, format));
        }
        let separator = child(settings, "separator")
            .and_then(|node| node.text())
            .unwrap_or("; ")
            .replace('\n', " ");
        (!parts.is_empty()).then(|| (parts.join(&separator), font))
    }

    fn pie(
        &self,
        drawing: &mut Drawing,
        plot: &Plot,
        categories: &[String],
        base: &Font,
        room: Area,
    ) {
        let radius = room.width().min(room.height()) / 2.0 * 0.95;
        let center = (
            (room.left + room.right) / 2.0,
            (room.top + room.bottom) / 2.0,
        );
        let ring = is(&plot.node, "doughnutChart");
        let hole = if ring {
            value(Some(plot.node), "holeSize")
                .and_then(|value| real(value.trim_end_matches('%')))
                .unwrap_or(50.0)
                / 100.0
                * radius
        } else {
            0.0
        };
        let start = value(Some(plot.node), "firstSliceAng")
            .and_then(real)
            .unwrap_or(0.0);
        let shown = if ring { plot.series.len() } else { 1 };
        let thickness = (radius - hole) / shown.max(1) as f64;
        for (ring_index, series) in plot.series.iter().take(shown).enumerate() {
            let inner = hole + thickness * ring_index as f64;
            let outer = inner + thickness;
            let total = series.values.iter().flatten().map(|v| v.abs()).sum::<f64>();
            if total <= 0.0 {
                continue;
            }
            let mut angle = start.to_radians();
            for (index, number) in series.values.iter().enumerate() {
                let sweep = number.unwrap_or(0.0).abs() / total * std::f64::consts::TAU;
                let middle = angle + sweep / 2.0;
                let own = children(series.node, "dPt").find(|point| number_is(*point, index));
                let explosion = value(own, "explosion")
                    .or_else(|| value(Some(series.node), "explosion"))
                    .and_then(real)
                    .unwrap_or(0.0)
                    / 100.0
                    * radius;
                let center = (
                    center.0 + explosion * middle.sin(),
                    center.1 - explosion * middle.cos(),
                );
                let at = |radius: f64, angle: f64| {
                    (
                        center.0 + radius * angle.sin(),
                        center.1 - radius * angle.cos(),
                    )
                };
                // Enough straight pieces to look round, also for a whole circle.
                let steps = (sweep / 0.02).ceil().max(1.0) as usize;
                let arc = |radius: f64| {
                    (0..=steps)
                        .map(move |step| at(radius, angle + sweep * step as f64 / steps as f64))
                };
                let mut points = arc(outer).collect::<Vec<_>>();
                if inner > 0.0 {
                    let mut back = arc(inner).collect::<Vec<_>>();
                    back.reverse();
                    points.extend(back);
                } else {
                    points.push(center);
                }
                let mut paint = ink("fill", &self.point_color(plot, series, index));
                if let Some((color, width)) = self
                    .chart_line(own, None)
                    .or_else(|| self.chart_line(Some(series.node), None))
                {
                    let _ = write!(
                        paint,
                        " stroke-width=\"{width:.1}\" {}",
                        ink("stroke", &color)
                    );
                }
                if sweep > 0.0 {
                    drawing.path(&points, false, true, &paint);
                }
                if let Some((text, font)) = self.label(plot, series, index, categories, base) {
                    let outside = child(series.node, "dLbls")
                        .and_then(|labels| value(Some(labels), "dLblPos"))
                        == Some("outEnd");
                    let distance = if outside {
                        outer + font.size
                    } else if inner > 0.0 {
                        (inner + outer) / 2.0
                    } else {
                        outer * 0.7
                    };
                    drawing.text(at(distance, middle), "middle", &font, 0.0, &text);
                }
                angle += sweep;
            }
        }
    }

    fn radar(
        &self,
        drawing: &mut Drawing,
        plot: &Plot,
        categories: &[String],
        base: &Font,
        room: Area,
    ) {
        let font = self.chart_font(plot.base.and_then(|axis| child(axis, "txPr")), base);
        let radius = room.width().min(room.height()) / 2.0 - font.size * 1.5;
        let center = (
            (room.left + room.right) / 2.0,
            (room.top + room.bottom) / 2.0,
        );
        let values = || {
            plot.series
                .iter()
                .flat_map(|s| s.values.iter().flatten().copied())
        };
        let range = axis_range(
            plot.axis,
            values().fold(f64::INFINITY, f64::min).min(0.0),
            values().fold(f64::NEG_INFINITY, f64::max),
            false,
        );
        let count = categories.len().max(1) as f64;
        let at = |index: usize, value: f64| {
            let angle = std::f64::consts::TAU * index as f64 / count;
            let distance = (value - range.0) / (range.1 - range.0) * radius;
            (
                center.0 + distance * angle.sin(),
                center.1 - distance * angle.cos(),
            )
        };
        let grid = self
            .chart_line(
                plot.axis.and_then(|axis| child(axis, "majorGridlines")),
                Some(("#D9D9D9", 0.75)),
            )
            .unwrap_or_else(|| ("#D9D9D9".into(), 1.0));
        let paint = format!(
            "fill=\"none\" stroke-width=\"{:.1}\" {}",
            grid.1,
            ink("stroke", &grid.0)
        );
        for tick in ticks(range) {
            let web = (0..categories.len())
                .map(|index| at(index, tick))
                .collect::<Vec<_>>();
            drawing.path(&web, false, true, &paint);
        }
        for (index, category) in categories.iter().enumerate() {
            let (x, y) = at(
                index,
                range.1 + (range.1 - range.0) * font.size / radius.max(1.0),
            );
            drawing.text((x, y), "middle", &font, 0.0, category);
        }
        let filled = value(Some(plot.node), "radarStyle") == Some("filled");
        for series in &plot.series {
            let points = series
                .values
                .iter()
                .enumerate()
                .map(|(index, value)| at(index, value.unwrap_or(range.0)))
                .collect::<Vec<_>>();
            let paint = if filled {
                ink("fill", &series.color)
            } else {
                let width = 2.25 * EMU_PER_POINT * self.deck.scale;
                format!(
                    "fill=\"none\" stroke-width=\"{width:.1}\" {}",
                    ink("stroke", &series.color)
                )
            };
            drawing.path(&points, false, true, &paint);
        }
    }

    /// Bars, lines, areas and points between axes.
    fn grid(
        &self,
        drawing: &mut Drawing,
        plots: &[Plot],
        categories: &[String],
        base: &Font,
        room: Area,
        exact: bool,
    ) {
        let sideways = plots
            .iter()
            .any(|plot| value(Some(plot.node), "barDir") == Some("bar"));
        // Each value axis has a range of its own; a second one stands on the other side.
        let mut scales: Vec<(Option<Node>, AxisRange, bool)> = Vec::new();
        for plot in plots {
            if scales.iter().any(|(axis, ..)| *axis == plot.axis) {
                continue;
            }
            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
            let mut percent = false;
            for plot in plots.iter().filter(|other| other.axis == plot.axis) {
                percent |= plot.percent;
                for index in 0..categories.len() {
                    for (from, to) in spans(plot, index) {
                        if !plot.stacked {
                            low = low.min(to);
                        } else {
                            low = low.min(from.min(to));
                        }
                        high = high.max(from.max(to));
                    }
                }
                if plot.kind != Kind::Scatter && plot.kind != Kind::Line {
                    (low, high) = (low.min(0.0), high.max(0.0));
                }
            }
            scales.push((
                plot.axis,
                axis_range(plot.axis, low, high, percent),
                percent,
            ));
        }
        let scatter = plots.iter().find(|plot| plot.kind == Kind::Scatter);
        let across = scatter.map(|plot| {
            let values = || {
                plot.series
                    .iter()
                    .flat_map(|series| (0..series.values.len()).map(|index| x_value(series, index)))
            };
            axis_range(
                plot.base,
                values().fold(f64::INFINITY, f64::min),
                values().fold(f64::NEG_INFINITY, f64::max),
                false,
            )
        });
        let base_axis = plots[0].base;
        let hidden = |axis: Option<Node>| axis.is_none() || on(axis, "delete");
        let label_font =
            |axis: Option<Node>| self.chart_font(axis.and_then(|axis| child(axis, "txPr")), base);
        let no_labels =
            |axis: Option<Node>| hidden(axis) || value(axis, "tickLblPos") == Some("none");
        let format_of = |axis: Option<Node>, percent: bool| {
            let own = axis
                .and_then(|axis| child(axis, "numFmt"))
                .and_then(|format| format.attribute("formatCode"))
                .filter(|format| !percent || format.contains('%'))
                .unwrap_or(if percent { "0%" } else { "General" });
            own.to_string()
        };
        let mut area = room;
        let base_font = label_font(base_axis);
        let base_labels = match across {
            Some(range) => ticks(range)
                .map(|tick| formatted(tick, &format_of(base_axis, false)))
                .collect(),
            None => categories.to_vec(),
        };
        let widest = |labels: &[String], size: f64| {
            labels
                .iter()
                .map(|label| width(label, size))
                .fold(0.0, f64::max)
        };
        let value_labels = scales
            .iter()
            .map(|(axis, range, percent)| {
                ticks(*range)
                    .map(|tick| formatted(tick, &format_of(*axis, *percent)))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let titled = |axis: Option<Node>| {
            axis.filter(|axis| !on(Some(*axis), "delete"))
                .and_then(|axis| child(axis, "title"))
                .and_then(|title| {
                    let text = title
                        .descendants()
                        .find(|node| is(node, "rich"))
                        .map(plain_text)?;
                    Some((text.replace('\n', " "), self.chart_font(Some(title), base)))
                })
        };
        if !exact {
            for (index, (axis, ..)) in scales.iter().enumerate() {
                let font = label_font(*axis);
                let labels = if no_labels(*axis) {
                    0.0
                } else if sideways {
                    font.size * 1.6
                } else {
                    widest(&value_labels[index], font.size) + font.size * 0.6
                };
                let title = titled(*axis).map_or(0.0, |(_, font)| font.size * 1.6);
                match (sideways, index) {
                    (true, 0) => area.bottom -= labels + title,
                    (true, _) => area.top += labels + title,
                    (false, 0) => area.left += labels + title,
                    (false, _) => area.right -= labels + title,
                }
            }
            let labels = if no_labels(base_axis) {
                0.0
            } else if sideways {
                (widest(&base_labels, base_font.size) + base_font.size * 0.6)
                    .min(room.width() * 0.4)
            } else {
                base_font.size * 1.6
            };
            let title = titled(base_axis).map_or(0.0, |(_, font)| font.size * 1.6);
            if sideways {
                area.left += labels + title;
            } else {
                area.bottom -= labels + title;
            }
        }
        if area.width() < 4.0 || area.height() < 4.0 {
            area = room;
        }
        let reversed = |axis: Option<Node>| {
            value(axis.and_then(|axis| child(axis, "scaling")), "orientation") == Some("maxMin")
        };
        let (base_reversed, count) = (reversed(base_axis), categories.len().max(1) as f64);
        // Position along the category axis, as a share, and along a value axis.
        let along = |share: f64| {
            let share = if base_reversed { 1.0 - share } else { share };
            if sideways {
                area.bottom - share * area.height()
            } else {
                area.left + share * area.width()
            }
        };
        let level = |scale: usize, value: f64| {
            let (axis, (low, high, _), _) = scales[scale];
            let mut share = ((value - low) / (high - low)).clamp(0.0, 1.0);
            if reversed(axis) {
                share = 1.0 - share;
            }
            if sideways {
                area.left + share * area.width()
            } else {
                area.bottom - share * area.height()
            }
        };
        let place = |along: f64, level: f64| {
            if sideways {
                (level, along)
            } else {
                (along, level)
            }
        };
        let plot_area = plots[0].node.parent();
        if let Some(Some(color)) = self.chart_fill(plot_area) {
            drawing.rect(area, &ink("fill", &color));
        }
        for (index, (axis, range, _)) in scales.iter().enumerate() {
            let font = label_font(*axis);
            let lines = axis.and_then(|axis| child(axis, "majorGridlines"));
            let grid =
                lines.and_then(|lines| self.chart_line(Some(lines), Some(("#D9D9D9", 0.75))));
            for (tick, label) in ticks(*range).zip(&value_labels[index]) {
                let at = level(index, tick);
                if let Some(grid) = &grid {
                    let (from, to) = if sideways {
                        ((at, area.top), (at, area.bottom))
                    } else {
                        ((area.left, at), (area.right, at))
                    };
                    drawing.line(from, to, grid);
                }
                if no_labels(*axis) {
                    continue;
                }
                let (position, anchor) = match (sideways, index) {
                    (true, 0) => ((at, area.bottom + font.size), "middle"),
                    (true, _) => ((at, area.top - font.size * 0.8), "middle"),
                    (false, 0) => ((area.left - font.size * 0.5, at), "end"),
                    (false, _) => ((area.right + font.size * 0.5, at), "start"),
                };
                drawing.text(position, anchor, &font, 0.0, label);
            }
            if let Some((text, font)) = titled(*axis) {
                let middle = (
                    (area.left + area.right) / 2.0,
                    (area.top + area.bottom) / 2.0,
                );
                let (position, turn) = match (sideways, index) {
                    (true, 0) => ((middle.0, room.bottom - font.size * 0.6), 0.0),
                    (true, _) => ((middle.0, room.top + font.size * 0.6), 0.0),
                    (false, 0) => ((room.left + font.size * 0.6, middle.1), -90.0),
                    (false, _) => ((room.right - font.size * 0.6, middle.1), 90.0),
                };
                drawing.text(position, "middle", &font, turn, &text);
            }
        }
        // Lines without columns beside them start on the axis when the chart asks for it.
        let on_ticks = value(scales[0].0, "crossBetween") == Some("midCat");
        let slot = |index: usize| {
            if on_ticks && categories.len() > 1 {
                index as f64 / (count - 1.0)
            } else {
                (index as f64 + 0.5) / count
            }
        };
        let bars = plots
            .iter()
            .filter(|plot| plot.kind == Kind::Bar)
            .collect::<Vec<_>>();
        let by_kind = |kind: Kind| match kind {
            Kind::Area => 0,
            Kind::Bar => 1,
            _ => 2,
        };
        let mut order = plots.iter().collect::<Vec<_>>();
        order.sort_by_key(|plot| by_kind(plot.kind));
        let mut labels = Vec::new();
        for plot in order {
            let scale = scales
                .iter()
                .position(|(axis, ..)| *axis == plot.axis)
                .unwrap_or(0);
            let (low, high, _) = scales[scale].1;
            let floor = 0f64.clamp(low, high);
            match plot.kind {
                Kind::Bar => {
                    // Columns on different axes stand in front of each other.
                    let columns = if plot.stacked { 1 } else { plot.series.len() };
                    let setting = |name: &str, default: f64| {
                        value(Some(plot.node), name)
                            .and_then(|value| real(value.trim_end_matches('%')))
                            .unwrap_or(default)
                            / 100.0
                    };
                    let overlap = if plot.stacked {
                        0.0
                    } else {
                        setting("overlap", 0.0)
                    };
                    let units = 1.0 + (columns as f64 - 1.0) * (1.0 - overlap);
                    let bar = 1.0 / count / (units + setting("gapWidth", 150.0));
                    debug_assert!(!bars.is_empty());
                    for index in 0..categories.len() {
                        for (series_index, (from, to)) in spans(plot, index).into_iter().enumerate()
                        {
                            let series = &plot.series[series_index];
                            if series.values.get(index).copied().flatten().is_none() {
                                continue;
                            }
                            let column = if plot.stacked {
                                0.0
                            } else {
                                series_index as f64
                            };
                            let start = (index as f64 + 0.5) / count - bar * units / 2.0
                                + bar * column * (1.0 - overlap);
                            let a = place(along(start), level(scale, from.max(low)));
                            let b = place(along(start + bar), level(scale, to));
                            let mut paint = ink("fill", &self.point_color(plot, series, index));
                            if let Some((color, width)) = self.chart_line(Some(series.node), None) {
                                let _ = write!(
                                    paint,
                                    " stroke-width=\"{width:.1}\" {}",
                                    ink("stroke", &color)
                                );
                            }
                            if self.chart_fill(Some(series.node)) == Some(None) {
                                paint = "fill=\"none\"".into();
                            }
                            let column = Area {
                                left: a.0,
                                top: a.1,
                                right: b.0,
                                bottom: b.1,
                            };
                            drawing.rect(column, &paint);
                            let Some((text, font)) =
                                self.label(plot, series, index, categories, base)
                            else {
                                continue;
                            };
                            let position = child(series.node, "dLbls")
                                .or_else(|| child(plot.node, "dLbls"))
                                .and_then(|labels| value(Some(labels), "dLblPos"))
                                .unwrap_or(if plot.stacked { "ctr" } else { "outEnd" });
                            let middle = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                            let sign = if to >= from { 1.0 } else { -1.0 };
                            let (at, anchor) = match (position, sideways) {
                                ("ctr", _) => (middle, "middle"),
                                ("inEnd", false) => {
                                    ((middle.0, b.1 + sign * font.size * 0.8), "middle")
                                }
                                ("inBase", false) => {
                                    ((middle.0, a.1 - sign * font.size * 0.8), "middle")
                                }
                                (_, false) => ((middle.0, b.1 - sign * font.size * 0.8), "middle"),
                                ("inEnd", true) => ((b.0 - font.size * 0.4, middle.1), "end"),
                                ("inBase", true) => ((a.0 + font.size * 0.4, middle.1), "start"),
                                (_, true) if to < from => {
                                    ((b.0 - font.size * 0.4, middle.1), "end")
                                }
                                (_, true) => ((b.0 + font.size * 0.4, middle.1), "start"),
                            };
                            labels.push((at, anchor, font, text));
                        }
                    }
                }
                Kind::Area => {
                    for (series_index, series) in plot.series.iter().enumerate() {
                        let (mut top, mut bottom) = (Vec::new(), Vec::new());
                        for index in 0..categories.len() {
                            let (from, to) = spans(plot, index)[series_index];
                            let x = along(slot(index));
                            top.push(place(x, level(scale, to)));
                            bottom.push(place(x, level(scale, from.max(floor.min(from)))));
                        }
                        bottom.reverse();
                        top.extend(bottom);
                        drawing.path(&top, false, true, &ink("fill", &series.color));
                    }
                }
                _ => {
                    for (series_index, series) in plot.series.iter().enumerate() {
                        let position = |index: usize| {
                            let number = series.values.get(index).copied().flatten()?;
                            let share = match across {
                                Some((low, high, _)) if plot.kind == Kind::Scatter => {
                                    (x_value(series, index) - low) / (high - low)
                                }
                                _ => slot(index),
                            };
                            let number = if plot.stacked {
                                spans(plot, index)[series_index].1
                            } else {
                                number
                            };
                            Some(place(along(share), level(scale, number)))
                        };
                        let points = (0..series.values.len()).map(position).collect::<Vec<_>>();
                        let default = (series.color.as_str(), 2.25);
                        let bubble = is(&plot.node, "bubbleChart");
                        let line = self
                            .chart_line(Some(series.node), Some(default))
                            .filter(|_| !bubble);
                        // PowerPoint smooths a line that does not say how it runs.
                        let smooth = !is(&plot.node, "radarChart")
                            && (child(series.node, "smooth").is_none()
                                || on(Some(series.node), "smooth"));
                        if let Some((color, width)) = line {
                            let paint = format!(
                                "fill=\"none\" stroke-linejoin=\"round\" stroke-linecap=\"round\" stroke-width=\"{width:.1}\" {}",
                                ink("stroke", &color)
                            );
                            // A missing value interrupts the line.
                            for run in points.split(Option::is_none) {
                                let run = run.iter().flatten().copied().collect::<Vec<_>>();
                                drawing.path(&run, smooth, false, &paint);
                            }
                        }
                        let marker = child(series.node, "marker");
                        let symbol = value(marker, "symbol");
                        let marked = bubble
                            || symbol.is_some_and(|symbol| symbol != "none")
                            || symbol.is_none()
                                && (plot.kind == Kind::Scatter || on(Some(plot.node), "marker"));
                        let size = value(marker, "size").and_then(real).unwrap_or(5.0)
                            * EMU_PER_POINT
                            * self.deck.scale
                            / 2.0;
                        let largest = plot
                            .series
                            .iter()
                            .flat_map(|series| series.sizes.iter().flatten())
                            .fold(0.0, |a: f64, b| a.max(b.abs()));
                        let color = self
                            .chart_fill(marker)
                            .flatten()
                            .unwrap_or_else(|| series.color.clone());
                        for (index, point) in points.iter().enumerate() {
                            let Some((x, y)) = *point else { continue };
                            let radius = if bubble && largest > 0.0 {
                                let size =
                                    series.sizes.get(index).copied().flatten().unwrap_or(0.0);
                                (size.abs() / largest).sqrt() * area.width().min(area.height())
                                    / 8.0
                            } else {
                                size
                            };
                            if marked {
                                let square = Area {
                                    left: x - radius,
                                    top: y - radius,
                                    right: x + radius,
                                    bottom: y + radius,
                                };
                                match symbol {
                                    Some("square" | "dash") if !bubble => drawing.rect(square, &ink("fill", &color)),
                                    Some("diamond") if !bubble => drawing.path(
                                        &[(x, y - radius), (x + radius, y), (x, y + radius), (x - radius, y)],
                                        false, true, &ink("fill", &color)),
                                    Some("triangle") if !bubble => drawing.path(
                                        &[(x, y - radius), (x + radius, y + radius), (x - radius, y + radius)],
                                        false, true, &ink("fill", &color)),
                                    _ => drawing.add(&format!(
                                        "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"{radius:.1}\" {}/>", ink("fill", &color))),
                                }
                            }
                            if let Some((text, font)) =
                                self.label(plot, series, index, categories, base)
                            {
                                labels.push((
                                    (x, y - radius - font.size * 0.7),
                                    "middle",
                                    font,
                                    text,
                                ));
                            }
                        }
                    }
                }
            }
        }
        for (at, anchor, font, text) in labels {
            drawing.text(at, anchor, &font, 0.0, &text);
        }
        if !hidden(base_axis) {
            let zero = 0f64.clamp(scales[0].1 .0, scales[0].1 .1);
            let at = level(0, zero);
            if let Some(line) = self.chart_line(base_axis, Some(("#D9D9D9", 0.75))) {
                drawing.line(place(along(0.0), at), place(along(1.0), at), &line);
            }
            if let (Some((text, font)), false) = (titled(base_axis), exact) {
                if sideways {
                    let at = (room.left + font.size * 0.6, (area.top + area.bottom) / 2.0);
                    drawing.text(at, "middle", &font, -90.0, &text);
                } else {
                    let at = (
                        (area.left + area.right) / 2.0,
                        room.bottom - font.size * 0.6,
                    );
                    drawing.text(at, "middle", &font, 0.0, &text);
                }
            }
        }
        if no_labels(base_axis) {
            return;
        }
        // Labels that do not fit beside each other are turned, and some are left out.
        let size = base_font.size;
        let room_for_one = if across.is_some() {
            area.width() / base_labels.len().max(1) as f64
        } else {
            area.width() / count
        };
        let turned =
            !sideways && widest(&base_labels, size) > room_for_one * 1.15 && across.is_none();
        let length = if sideways {
            area.height()
        } else {
            area.width()
        };
        let every = ((base_labels.len() as f64 * size * 1.2 / length).ceil() as usize).max(1);
        for (index, label) in base_labels.iter().enumerate() {
            if (turned || sideways) && index % every != 0 {
                continue;
            }
            let share = if across.is_some() {
                index as f64 / (base_labels.len().max(2) - 1) as f64
            } else {
                slot(index)
            };
            let at = along(share);
            if sideways {
                drawing.text((area.left - size * 0.5, at), "end", &base_font, 0.0, label);
            } else if turned {
                drawing.text(
                    (at, area.bottom + size * 0.8),
                    "end",
                    &base_font,
                    -45.0,
                    label,
                );
            } else {
                drawing.text((at, area.bottom + size), "middle", &base_font, 0.0, label);
            }
        }
    }
}

fn number_is(point: Node, index: usize) -> bool {
    number(child(point, "idx"), "val") == Some(index as f64)
}

/// Horizontal value of a scatter point; without one the points are counted.
fn x_value(series: &Series, index: usize) -> f64 {
    series
        .across
        .get(index)
        .copied()
        .flatten()
        .unwrap_or(index as f64 + 1.0)
}

/// Where each series starts and ends at category `index`, stacked if the chart says so.
fn spans(plot: &Plot, index: usize) -> Vec<(f64, f64)> {
    let values = plot
        .series
        .iter()
        .map(|series| series.values.get(index).copied().flatten().unwrap_or(0.0));
    if !plot.stacked {
        return values.map(|value| (0.0, value)).collect();
    }
    let total = values.clone().map(f64::abs).sum::<f64>();
    let (mut up, mut down) = (0.0, 0.0);
    values
        .map(|value| {
            let value = match plot.percent {
                true if total > 0.0 => value / total,
                _ => value,
            };
            let stack = if value >= 0.0 { &mut up } else { &mut down };
            let from = *stack;
            *stack += value;
            (from, *stack)
        })
        .collect()
}

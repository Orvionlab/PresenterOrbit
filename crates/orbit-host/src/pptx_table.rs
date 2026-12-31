//! Tables as one text layer per cell, with their borders as lines.
use super::super::pptx_package::children;
use super::super::pptx_text::{Fallback, Frame, Source};
use super::paint::{self, Paint};
use super::shapes::{self, Look, Stroke};
use super::{child, is, number, parse, Node, Origin, Rect, Walker, DEFAULT_TEXT_NAME, FARTHEST};
use serde_json::{json, Map, Value};

/// The part of a table that a style applies to.
struct Region<'n> {
    style: Node<'n, 'n>,
    rows: (usize, usize),
    columns: (usize, usize),
}

struct Cell<'n> {
    node: Node<'n, 'n>,
    row: usize,
    column: usize,
    rows: usize,
    columns: usize,
}

/// Style regions of a cell, strongest first.
fn regions<'n>(
    style: Option<Node<'n, 'n>>,
    properties: Option<Node>,
    cell: &Cell,
    (rows, columns): (usize, usize),
) -> Vec<Region<'n>> {
    let Some(style) = style else {
        return Vec::new();
    };
    let on = |name: &str| {
        properties
            .and_then(|node| node.attribute(name))
            .is_some_and(|value| matches!(value, "1" | "true"))
    };
    let (first_row, last_row) = (on("firstRow"), on("lastRow"));
    let (first_col, last_col) = (on("firstCol"), on("lastCol"));
    let all = ((0, rows), (0, columns));
    let row = (cell.row, cell.row + 1);
    let column = (cell.column, cell.column + 1);
    let mut found = Vec::new();
    let mut add = |applies: bool, name: &str, rows: (usize, usize), columns: (usize, usize)| {
        if let Some(style) = child(style, name).filter(|_| applies) {
            found.push(Region {
                style,
                rows,
                columns,
            });
        }
    };
    let (top, bottom) = (cell.row == 0, cell.row + cell.rows == rows);
    let (left, right) = (cell.column == 0, cell.column + cell.columns == columns);
    add(first_row && first_col && top && left, "nwCell", row, column);
    add(first_row && last_col && top && right, "neCell", row, column);
    add(
        last_row && first_col && bottom && left,
        "swCell",
        row,
        column,
    );
    add(
        last_row && last_col && bottom && right,
        "seCell",
        row,
        column,
    );
    add(first_row && top, "firstRow", row, all.1);
    add(last_row && bottom, "lastRow", (rows - 1, rows), all.1);
    add(first_col && left, "firstCol", all.0, column);
    add(last_col && right, "lastCol", all.0, (columns - 1, columns));
    let in_body = !(first_row && top || last_row && bottom);
    let band = |index: usize, header: bool| (index - usize::from(header)).is_multiple_of(2);
    if on("bandRow") && in_body {
        let name = if band(cell.row, first_row) {
            "band1H"
        } else {
            "band2H"
        };
        add(true, name, row, all.1);
    }
    if on("bandCol") && !(first_col && left || last_col && right) {
        let name = if band(cell.column, first_col) {
            "band1V"
        } else {
            "band2V"
        };
        add(true, name, all.0, column);
    }
    add(true, "wholeTbl", all.0, all.1);
    found
}

impl<'a> Walker<'_, 'a> {
    pub(super) fn table(&mut self, name: &str, table: Node, rect: &Rect) {
        let text = self.deck.table_styles.clone();
        let document = match text.as_deref().map(parse).transpose() {
            Ok(document) => document,
            Err(error) => {
                self.lose(format!("table {name}: {error}"));
                None
            }
        };
        let properties = child(table, "tblPr");
        let id = properties
            .and_then(|node| child(node, "tableStyleId"))
            .and_then(|node| node.text());
        let style = document.as_ref().and_then(|document| {
            document
                .descendants()
                .find(|node| is(node, "tblStyle") && node.attribute("styleId") == id)
        });
        // PowerPoint knows its own styles by number; "No Style, No Grid" has nothing to show.
        if id.is_some_and(|id| id != "{2D5ABB26-0587-4C30-8999-92F81FD0307C}") && style.is_none() {
            self.lose(format!("the style of table {name} is not in the file"));
        }
        self.cells(name, table, properties, style, rect);
    }

    fn cells<'n>(
        &mut self,
        name: &str,
        table: Node<'n, 'n>,
        properties: Option<Node<'n, 'n>>,
        style: Option<Node<'n, 'n>>,
        rect: &Rect,
    ) {
        let scale = self.deck.scale;
        let mut widths = child(table, "tblGrid")
            .into_iter()
            .flat_map(|grid| children(grid, "gridCol"))
            .map(|column| number(Some(column), "w").unwrap_or(0.0).max(0.0))
            .collect::<Vec<_>>();
        let rows = children(table, "tr").collect::<Vec<_>>();
        let mut heights = rows
            .iter()
            .map(|row| (number(Some(*row), "h").unwrap_or(0.0) * scale).clamp(0.0, FARTHEST))
            .collect::<Vec<_>>();
        let total = widths.iter().sum::<f64>();
        if total <= 0.0 || rows.is_empty() {
            self.lose(format!("table {name} has no cells"));
            return;
        }
        for width in &mut widths {
            *width *= rect.w / total;
        }
        let size = (rows.len(), widths.len());
        let mut cells = Vec::new();
        for (row, node) in rows.iter().enumerate() {
            for (column, node) in children(*node, "tc").enumerate().take(size.1) {
                let span = |name: &str, room: usize| {
                    (number(Some(node), name).unwrap_or(1.0) as usize).clamp(1, room)
                };
                let merged = ["hMerge", "vMerge"]
                    .iter()
                    .any(|name| matches!(node.attribute(*name), Some("1" | "true")));
                if !merged {
                    cells.push(Cell {
                        node,
                        row,
                        column,
                        rows: span("rowSpan", size.0 - row),
                        columns: span("gridSpan", size.1 - column),
                    });
                }
            }
        }
        // Text first, because it decides how high the rows are.
        let mut texts = Vec::new();
        for cell in &cells {
            let regions = regions(style, properties, cell, size);
            let layer = self.cell_text(cell, &regions, &widths);
            if let Some((_, height)) = &layer {
                let last = cell.row + cell.rows - 1;
                let have = heights[cell.row..=last].iter().sum::<f64>();
                heights[last] += (height - have).max(0.0);
            }
            texts.push((regions, layer.map(|(layer, _)| layer)));
        }
        let at = |sizes: &[f64], index: usize| sizes[..index].iter().sum::<f64>();
        // Rows grow downwards from the top edge.
        let rect = rect.part([0.0, 0.0, rect.w, at(&heights, size.0)]);
        // Line of each cell edge, by horizontal or vertical, row and column.
        let mut across = vec![vec![None; size.1]; size.0 + 1];
        let mut down = vec![vec![None; size.1 + 1]; size.0];
        for (cell, (regions, text)) in cells.iter().zip(texts) {
            let area = rect.part([
                at(&widths, cell.column),
                at(&heights, cell.row),
                at(&widths, cell.column + cell.columns),
                at(&heights, cell.row + cell.rows),
            ]);
            let owner = format!("a cell of table {name}");
            let own = child(cell.node, "tcPr");
            let fill = match own.and_then(paint::fill_child) {
                Some(fill) => self.paint(fill, Origin::Own, None, &area, &owner),
                None => self.region_fill(&regions, &area, &owner),
            };
            let look = Look {
                name: name.to_string(),
                fill,
                stroke: None,
                effects: Map::new(),
            };
            let filled = !matches!(look.fill, Paint::None);
            match text {
                Some(mut layer) => {
                    if let (true, Some(fill)) = (filled, look.fields()) {
                        shapes::extend(&mut layer, &fill);
                    }
                    let turn = Frame::turn_of(own);
                    shapes::place(&mut layer, &area.text([0.0, 0.0, area.w, area.h], turn));
                    self.push(layer);
                }
                None if filled => self.shape_layers(cell.node, &look, &area),
                None => {}
            }
            let (bottom, right) = (cell.row + cell.rows, cell.column + cell.columns);
            for column in cell.column..right {
                self.edge(&mut across[cell.row][column], cell, &regions, "T", size);
                self.edge(&mut across[bottom][column], cell, &regions, "B", size);
            }
            for edges in &mut down[cell.row..bottom] {
                self.edge(&mut edges[cell.column], cell, &regions, "L", size);
                self.edge(&mut edges[right], cell, &regions, "R", size);
            }
        }
        // Lines end at the outer side of the lines that they meet, so the corners are closed and
        // nothing sticks out.
        let half = |edge: &Option<(Line, bool)>| match edge {
            Some((Some((_, width, _)), _)) => width / 2.0,
            _ => 0.0,
        };
        let beside = |index: usize| index.saturating_sub(1)..=index;
        let half_down = |row: usize, column: usize| {
            beside(row)
                .filter_map(|row| down.get(row))
                .map(|edges| half(&edges[column]))
                .fold(0.0, f64::max)
        };
        let half_across = |row: usize, column: usize| {
            beside(column)
                .filter_map(|column| across[row].get(column))
                .map(half)
                .fold(0.0, f64::max)
        };
        // Neighbouring edges that look the same are one line.
        for (row, edges) in across.iter().enumerate() {
            let y = at(&heights, row);
            for (first, last, line) in joined(edges) {
                self.border(
                    name,
                    &rect,
                    [at(&widths, first), y, at(&widths, last), y],
                    [half_down(row, first), half_down(row, last)],
                    line,
                );
            }
        }
        for column in 0..=size.1 {
            let x = at(&widths, column);
            let edges = down
                .iter()
                .map(|row| row[column].clone())
                .collect::<Vec<_>>();
            for (first, last, line) in joined(&edges) {
                self.border(
                    name,
                    &rect,
                    [x, at(&heights, first), x, at(&heights, last)],
                    [half_across(first, column), half_across(last, column)],
                    line,
                );
            }
        }
    }

    /// The text layer of a cell and the height it needs.
    fn cell_text(
        &mut self,
        cell: &Cell,
        regions: &[Region],
        widths: &[f64],
    ) -> Option<(Value, f64)> {
        let styles = regions
            .iter()
            .filter_map(|region| child(region.style, "tcTxStyle"))
            .collect::<Vec<_>>();
        let switch = |name: &str| {
            styles
                .iter()
                .find_map(|style| style.attribute(name))
                .map(|value| value == "on")
        };
        let color = styles.iter().find_map(|style| {
            self.theme
                .color(*style, None)
                .or_else(|| self.theme.color(child(*style, "fontRef")?, None))
        });
        let body = child(cell.node, "txBody")?;
        let own = child(cell.node, "tcPr").into_iter().collect::<Vec<_>>();
        let at = format!("slide {}", self.number);
        let source = Source {
            body,
            near: child(body, "lstStyle").into_iter().collect(),
            fallback: Fallback {
                color,
                bold: switch("b"),
                italic: switch("i"),
            },
            far: self.default_text().into_iter().collect(),
            slide: self.number,
            scale: self.deck.scale,
            frame: Frame::new(&own, self.deck.scale, self.report, &at),
        };
        let width = widths[cell.column..cell.column + cell.columns].iter().sum();
        let turned = source.frame.turn != 0.0;
        // Turned text wraps at the height of its cell, so it does not make the cell higher.
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            w: if turned { 16_384.0 } else { width },
            h: 1.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
        };
        let layer = self.text(DEFAULT_TEXT_NAME, &source, &rect, None)?;
        let height = layer["bounds"]["height"].as_f64().unwrap_or_default();
        Some((layer, if turned { 0.0 } else { height }))
    }

    fn region_fill(&mut self, regions: &[Region], area: &Rect, owner: &str) -> Paint {
        for region in regions {
            let Some(style) = child(region.style, "tcStyle") else {
                continue;
            };
            if let Some(fill) = child(style, "fill").and_then(paint::fill_child) {
                return self.paint(fill, Origin::Theme, None, area, owner);
            }
            if let Some(reference) = child(style, "fillRef") {
                let theme = self.theme;
                let color = theme.color(reference, None);
                let index = number(Some(reference), "idx").unwrap_or(0.0) as usize;
                if let Some(fill) = theme.fill(index) {
                    return self.paint(fill, Origin::Theme, color.as_deref(), area, owner);
                }
            }
        }
        Paint::None
    }

    /// Resolves one side of a cell. A line of the cell itself wins from one of the table style.
    fn edge(
        &self,
        edge: &mut Option<(Line, bool)>,
        cell: &Cell,
        regions: &[Region],
        side: &str,
        size: (usize, usize),
    ) {
        let own = child(cell.node, "tcPr").and_then(|node| child(node, &format!("ln{side}")));
        if let Some(own) = own.filter(|line| paint::fill_child(*line).is_some()) {
            if let Some(line) = self.line(own, None) {
                *edge = Some((Some(line), true));
            } else if edge.is_none() {
                *edge = Some((None, true));
            }
            return;
        }
        if edge
            .as_ref()
            .is_some_and(|(line, own)| *own || line.is_some())
        {
            return;
        }
        for region in regions {
            let (name, outside) = match side {
                "T" => ("top", cell.row == region.rows.0),
                "B" => ("bottom", cell.row + cell.rows == region.rows.1.min(size.0)),
                "L" => ("left", cell.column == region.columns.0),
                _ => (
                    "right",
                    cell.column + cell.columns == region.columns.1.min(size.1),
                ),
            };
            let name = match (outside, side) {
                (true, _) => name,
                (false, "T" | "B") => "insideH",
                _ => "insideV",
            };
            let Some(border) = child(region.style, "tcStyle")
                .and_then(|style| child(style, "tcBdr"))
                .and_then(|borders| child(borders, name))
            else {
                continue;
            };
            let line = match (child(border, "ln"), child(border, "lnRef")) {
                (Some(line), _) => self.line(line, None),
                (None, Some(reference)) => {
                    let color = self.theme.color(reference, None);
                    let index = number(Some(reference), "idx").unwrap_or(0.0) as usize;
                    self.theme
                        .style("lnStyleLst", index)
                        .and_then(|line| self.line(line, color.as_deref()))
                }
                _ => None,
            };
            *edge = Some((line, false));
            return;
        }
    }

    fn line(&self, line: Node, ph: Option<&str>) -> Option<(String, f64, &'static str)> {
        let color = self.theme.color(child(line, "solidFill")?, ph)?;
        let dash = child(line, "prstDash").and_then(|dash| dash.attribute("val"));
        let width = shapes::line_width(Some(line), None, self.deck.scale);
        Some((color, width, shapes::dash(dash)))
    }

    /// A line over `area` that is longer by `extra` at its start and end.
    fn border(
        &mut self,
        name: &str,
        rect: &Rect,
        area: [f64; 4],
        extra: [f64; 2],
        line: &LineStyle,
    ) {
        let (color, width, style) = line;
        let stroke = Stroke {
            color: color.clone(),
            width: *width,
            style,
            line: None,
        };
        let [left, top, right, bottom] = area;
        let along = if top == bottom {
            (1.0, 0.0)
        } else {
            (0.0, 1.0)
        };
        let extend = |rect: &Rect, [left, top, right, bottom]: [f64; 4]| {
            rect.part([
                left - extra[0] * along.0,
                top - extra[0] * along.1,
                right + extra[1] * along.0,
                bottom + extra[1] * along.1,
            ])
        };
        let mut layer = if rect.rotation == 0.0 {
            // Cells lie on whole pixels. The ends keep their fraction, as the line widths do.
            let mut line = rect.part(area);
            let (x, y) = (line.x.round(), line.y.round());
            line.w = (line.x + line.w).round() - x;
            line.h = (line.y + line.h).round() - y;
            (line.x, line.y) = (x, y);
            let line = extend(&line, [0.0, 0.0, line.w, line.h]);
            let mut layer = shapes::straight(name, &line, &stroke);
            layer["bounds"] = json!({
                "x": line.x, "y": line.y, "width": line.w.max(1.0), "height": line.h.max(1.0),
            });
            layer
        } else {
            shapes::straight(name, &extend(rect, [left, top, right, bottom]), &stroke)
        };
        layer["strokeCap"] = json!("flat");
        self.push(layer);
    }
}

type LineStyle = (String, f64, &'static str);
type Line = Option<LineStyle>;

/// Runs of equal neighbouring edges as first index, end index and line.
fn joined(edges: &[Option<(Line, bool)>]) -> Vec<(usize, usize, &LineStyle)> {
    let mut runs: Vec<(usize, usize, &LineStyle)> = Vec::new();
    for (index, edge) in edges.iter().enumerate() {
        let Some((Some(line), _)) = edge else {
            continue;
        };
        match runs.last_mut() {
            Some((_, end, last)) if *end == index && *last == line => *end = index + 1,
            _ => runs.push((index, index + 1, line)),
        }
    }
    runs
}

use serde_json::{json, Value};

pub const ZOOM_STEPS: [f32; 7] = [0.25, 0.5, 0.75, 1., 1.25, 1.5, 2.];
pub const HANDLES: [&str; 8] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];
const MIN_LAYER_EXTENT: f32 = 8.;
const SNAP_DISTANCE: f32 = 6.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}
impl Point {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    pub fn minus(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Bounds {
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x <= self.x + self.width && p.y <= self.y + self.height
    }
    pub fn within_slide(self, slide: Point) -> bool {
        self.x >= 0.
            && self.y >= 0.
            && self.x + self.width <= slide.x
            && self.y + self.height <= slide.y
    }
    pub fn value(self) -> Value {
        json!({"x":self.x as i64,"y":self.y as i64,"width":self.width as i64,"height":self.height as i64})
    }
    pub fn handle(self, handle: &str) -> Point {
        Point::new(
            self.x
                + if handle.contains('w') {
                    0.
                } else if handle.contains('e') {
                    self.width
                } else {
                    self.width / 2.
                },
            self.y
                + if handle.contains('n') {
                    0.
                } else if handle.contains('s') {
                    self.height
                } else {
                    self.height / 2.
                },
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum Distribution {
    Horizontal,
    Vertical,
    Diagonal,
}

impl Distribution {
    pub fn distribute(self, objects: &mut [(usize, Bounds)]) {
        let center = |bounds: Bounds| {
            Point::new(bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.)
        };
        let coordinate = |bounds: Bounds| match self {
            Self::Vertical => center(bounds).y,
            Self::Horizontal | Self::Diagonal => center(bounds).x,
        };
        objects.sort_by(|(_, a), (_, b)| coordinate(*a).total_cmp(&coordinate(*b)));
        let [(_, first), middle @ .., (_, last)] = objects else {
            return;
        };
        let intervals = (middle.len() + 1) as f32;
        if matches!(self, Self::Diagonal) {
            let start = center(*first);
            let delta = center(*last).minus(start);
            for (index, (_, bounds)) in middle.iter_mut().enumerate() {
                let fraction = (index + 1) as f32 / intervals;
                bounds.x = round(start.x + delta.x * fraction - bounds.width / 2.);
                bounds.y = round(start.y + delta.y * fraction - bounds.height / 2.);
            }
        } else {
            let axis = |bounds: Bounds| match self {
                Self::Vertical => (bounds.y, bounds.height),
                _ => (bounds.x, bounds.width),
            };
            let (start, first_extent) = axis(*first);
            let end = axis(*last).0;
            let occupied: f32 = middle.iter().map(|(_, bounds)| axis(*bounds).1).sum();
            let gap = (end - start - first_extent - occupied) / intervals;
            let mut position = start + first_extent + gap;
            for (_, bounds) in middle {
                let extent = axis(*bounds).1;
                match self {
                    Self::Vertical => bounds.y = round(position),
                    _ => bounds.x = round(position),
                }
                position += extent + gap;
            }
        }
    }
}

fn number(value: &Value) -> Option<f32> {
    value.as_f64().filter(|n| n.is_finite()).map(|n| n as f32)
}
pub fn slide_size(slide: &Value) -> Point {
    Point::new(
        number(&slide["width"])
            .filter(|n| *n != 0.)
            .unwrap_or(1920.)
            .max(1.),
        number(&slide["height"])
            .filter(|n| *n != 0.)
            .unwrap_or(1080.)
            .max(1.),
    )
}
pub fn layer_bounds(layer: &Value, slide: Point) -> Bounds {
    let b = &layer["bounds"];
    Bounds {
        x: number(&b["x"]).unwrap_or(slide.x * 0.14),
        y: number(&b["y"]).unwrap_or(slide.y * 0.22),
        width: number(&b["width"])
            .filter(|n| *n > 0.)
            .unwrap_or(slide.x * 0.72),
        height: number(&b["height"])
            .filter(|n| *n > 0.)
            .unwrap_or(slide.y * 0.56),
    }
}
// JavaScript Math.round rounds negative halves towards positive infinity.
pub fn round(n: f32) -> f32 {
    (n + 0.5).floor()
}
pub fn move_bounds(b: Bounds, d: Point) -> Bounds {
    Bounds {
        x: round(b.x + d.x),
        y: round(b.y + d.y),
        width: round(b.width),
        height: round(b.height),
    }
}
pub fn resize_bounds(b: Bounds, handle: &str, d: Point) -> Bounds {
    let mut next = b;
    if handle.contains('w') {
        let dx = d.x.min(b.width - MIN_LAYER_EXTENT);
        next.x += dx;
        next.width -= dx;
    }
    if handle.contains('e') {
        next.width = (b.width + d.x).max(MIN_LAYER_EXTENT);
    }
    if handle.contains('n') {
        let dy = d.y.min(b.height - MIN_LAYER_EXTENT);
        next.y += dy;
        next.height -= dy;
    }
    if handle.contains('s') {
        next.height = (b.height + d.y).max(MIN_LAYER_EXTENT);
    }
    Bounds {
        x: round(next.x),
        y: round(next.y),
        width: round(next.width),
        height: round(next.height),
    }
}

#[derive(Clone, Copy)]
pub(super) struct ObjectAnchors {
    pub edges: bool,
    pub centers: bool,
}

impl ObjectAnchors {
    const ALL: Self = Self {
        edges: true,
        centers: true,
    };

    pub fn positions(self, start: f32, length: f32) -> impl Iterator<Item = f32> {
        [
            self.edges.then_some(start),
            self.centers.then_some(start + length / 2.),
            self.edges.then_some(start + length),
        ]
        .into_iter()
        .flatten()
    }
}

pub(super) fn other_object_bounds(
    slide: &Value,
    size: Point,
    selected: Option<usize>,
) -> impl Iterator<Item = Bounds> + '_ {
    slide["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(move |(index, layer)| Some(*index) != selected && layer["hidden"] != true)
        .map(move |(_, layer)| layer_bounds(layer, size))
}

pub(super) struct SnapTargets<'a> {
    pub slide: bool,
    pub objects: &'a [Bounds],
    pub anchors: ObjectAnchors,
}

impl SnapTargets<'_> {
    fn lines(
        &self,
        extent: f32,
        horizontal: bool,
    ) -> impl Iterator<Item = (f32, ObjectAnchors)> + '_ {
        self.slide
            .then_some(extent)
            .into_iter()
            .flat_map(|extent| {
                ObjectAnchors::ALL
                    .positions(0., extent)
                    .map(|line| (line, ObjectAnchors::ALL))
            })
            .chain(self.objects.iter().flat_map(move |object| {
                let (start, length) = if horizontal {
                    (object.x, object.width)
                } else {
                    (object.y, object.height)
                };
                self.anchors
                    .positions(start, length)
                    .map(|line| (line, self.anchors))
            }))
    }
}

fn nearest_snap_offset(offsets: impl Iterator<Item = f32>, tolerance: f32) -> f32 {
    offsets
        .filter(|offset| offset.abs() <= tolerance)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.)
}

fn snap_move_delta(
    bounds: Bounds,
    delta: Point,
    slide: Point,
    targets: &SnapTargets<'_>,
    tolerance: f32,
) -> Point {
    let offset = |start: f32, length: f32, extent: f32, horizontal: bool| {
        nearest_snap_offset(
            targets
                .lines(extent, horizontal)
                .flat_map(|(line, anchors)| {
                    anchors
                        .positions(start, length)
                        .map(move |anchor| line - anchor)
                }),
            tolerance,
        )
    };
    Point::new(
        delta.x + offset(bounds.x + delta.x, round(bounds.width), slide.x, true),
        delta.y + offset(bounds.y + delta.y, round(bounds.height), slide.y, false),
    )
}

fn snap_resize_delta(
    bounds: Bounds,
    handle: &str,
    delta: Point,
    slide: Point,
    targets: &SnapTargets<'_>,
    tolerance: f32,
) -> Point {
    let snap_side =
        |start: f32, length: f32, delta: f32, extent: f32, leading: char, trailing: char| {
            let end = start + length;
            let (edge, fixed, direction) = if handle.contains(leading) {
                (start, end, -1.)
            } else if handle.contains(trailing) {
                (end, start, 1.)
            } else {
                return delta;
            };
            if delta == 0. {
                return delta;
            }
            // The opposite edge stays put. The midpoint moves half as far as the dragged edge.
            delta
                + nearest_snap_offset(
                    targets
                        .lines(extent, leading == 'w')
                        .flat_map(|(line, anchors)| {
                            [
                                anchors.edges.then_some(line),
                                anchors.centers.then_some(2. * line - fixed),
                            ]
                            .into_iter()
                            .flatten()
                        })
                        .filter(|target| (*target - fixed) * direction >= MIN_LAYER_EXTENT)
                        .map(|target| target - (edge + delta)),
                    tolerance,
                )
        };
    Point::new(
        snap_side(bounds.x, bounds.width, delta.x, slide.x, 'w', 'e'),
        snap_side(bounds.y, bounds.height, delta.y, slide.y, 'n', 's'),
    )
}
pub fn patch_bounds(layer: &Value, slide: Point, next: Bounds) -> Value {
    let mut layer = layer.clone();
    let old = layer_bounds(&layer, slide);
    let local = layer["pathCoordinateSpace"] == "local";
    if next.width != old.width || next.height != old.height {
        if let Some(points) = layer["pathPoints"].as_array_mut() {
            let scale = if points.len() >= 2 {
                Point::new(next.width / old.width, next.height / old.height)
            } else {
                Point::new(1., 1.)
            };
            for point in points {
                for key in ["", "q0", "q1"] {
                    let target = if key.is_empty() {
                        &mut *point
                    } else {
                        if point.get(key).is_none_or(Value::is_null) {
                            continue;
                        }
                        &mut point[key]
                    };
                    let coordinate = |key: &str, origin: f32, factor: f32| {
                        number(&target[key])
                            .map(|n| if local { n } else { n - origin })
                            .unwrap_or(0.)
                            * factor
                    };
                    let (x, y) = (
                        coordinate("x", old.x, scale.x),
                        coordinate("y", old.y, scale.y),
                    );
                    target["x"] = json!(x);
                    target["y"] = json!(y);
                }
            }
            layer["pathCoordinateSpace"] = json!("local");
        }
    } else if !local {
        // A move translates absolute points in f64 so saved coordinates gain no float noise.
        let delta = (next.x as f64 - old.x as f64, next.y as f64 - old.y as f64);
        if let Some(points) = layer["pathPoints"].as_array_mut() {
            for point in points {
                for key in ["", "q0", "q1"] {
                    let target = if key.is_empty() {
                        &mut *point
                    } else {
                        if point.get(key).is_none_or(Value::is_null) {
                            continue;
                        }
                        &mut point[key]
                    };
                    for (axis, shift) in [("x", delta.0), ("y", delta.1)] {
                        if let Some(n) = target[axis].as_f64() {
                            target[axis] = json!(n + shift);
                        }
                    }
                }
            }
        }
    }
    layer["bounds"] = next.value();
    layer
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasView {
    pub zoom: f32,
    pub pan: Point,
    pub scale_factor: f32,
    pub viewport: Point,
    pub slide: Point,
    pub fit: bool,
}
impl CanvasView {
    pub fn new(slide: Point) -> Self {
        Self {
            zoom: 0.59,
            pan: Point::default(),
            scale_factor: 1.,
            viewport: Point::default(),
            slide,
            fit: true,
        }
    }
    pub fn origin(self) -> Point {
        Point::new(
            (self.viewport.x - self.slide.x * self.zoom) / 2. + self.pan.x,
            (self.viewport.y - self.slide.y * self.zoom) / 2. + self.pan.y,
        )
    }
    pub fn to_slide(self, p: Point) -> Point {
        let p = p.minus(self.origin());
        Point::new(p.x / self.zoom, p.y / self.zoom)
    }
    pub fn to_view(self, p: Point) -> Point {
        let o = self.origin();
        Point::new(o.x + p.x * self.zoom, o.y + p.y * self.zoom)
    }
    pub fn fit_zoom(&mut self) {
        self.zoom = normalize_zoom(
            ((self.viewport.x - 88.).max(1.) / self.slide.x)
                .min((self.viewport.y - 72.).max(1.) / self.slide.y)
                .min(1.),
        );
        self.pan = Point::default();
        self.fit = true;
    }
    pub fn set_zoom(&mut self, zoom: f32) {
        let center = Point::new(self.viewport.x / 2., self.viewport.y / 2.);
        let anchor = self.to_slide(center);
        self.zoom = normalize_zoom(zoom);
        self.pan = Point::new(
            (self.slide.x / 2. - anchor.x) * self.zoom,
            (self.slide.y / 2. - anchor.y) * self.zoom,
        );
        self.fit = false;
        self.clamp_pan();
    }
    pub fn pan_limits(self) -> Point {
        Point::new(
            ((self.slide.x * self.zoom - self.viewport.x) / 2.).max(0.) + 1500.,
            ((self.slide.y * self.zoom - self.viewport.y) / 2.).max(0.) + 1500.,
        )
    }
    pub fn clamp_pan(&mut self) {
        let limits = self.pan_limits();
        self.pan.x = self.pan.x.clamp(-limits.x, limits.x);
        self.pan.y = self.pan.y.clamp(-limits.y, limits.y);
    }
    pub fn raster(self) -> (u32, u32) {
        let w = self.slide.x * self.zoom * self.scale_factor;
        let h = self.slide.y * self.zoom * self.scale_factor;
        let shrink = (8192. / w.max(h))
            .min((33_554_432. / (w * h)).sqrt())
            .min(2. / (self.zoom * self.scale_factor))
            .min(1.);
        // GPUI rounds half a pixel down. A bitmap one pixel larger than its box is resampled and blurs text.
        let round = |length: f32| (length * shrink - 0.5).ceil().max(1.) as u32;
        (round(w), round(h))
    }
}
pub fn normalize_zoom(n: f32) -> f32 {
    if n.is_finite() && n > 0. {
        n.clamp(0.1, 2.)
    } else {
        0.59
    }
}
pub fn hit_layer(slide: &Value, view: CanvasView, p: Point) -> Option<usize> {
    let p = view.to_slide(p);
    let p = Point::new(round(p.x), round(p.y));
    slide["layers"]
        .as_array()?
        .iter()
        .rposition(|l| l["hidden"] != true && layer_bounds(l, view.slide).contains(p))
}
pub fn hit_handle(bounds: Bounds, p: Point) -> Option<&'static str> {
    HANDLES.into_iter().find(|h| {
        let c = bounds.handle(h);
        (c.x - p.x).abs() <= 5. && (c.y - p.y).abs() <= 5.
    })
}

pub fn roundness_handle(bounds: Bounds, roundness: f32) -> Option<(Point, f32)> {
    let end = (bounds.height / 2.).min(bounds.width / 2. - 10.);
    let travel = end - 10.;
    if travel < 6. {
        return None;
    }
    Some((
        Point::new(bounds.x + 10. + roundness * travel, bounds.y),
        travel,
    ))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Gesture {
    #[default]
    Idle,
    PendingMove {
        start: Point,
        bounds: Bounds,
    },
    Moving {
        start: Point,
        bounds: Bounds,
        current: Bounds,
    },
    Resizing {
        start: Point,
        bounds: Bounds,
        current: Bounds,
        handle: &'static str,
    },
    Rounding {
        start: Point,
        original: f32,
        current: f32,
        travel: f32,
    },
    Panning {
        start: Point,
        pan: Point,
    },
}
impl Gesture {
    pub fn manipulating_bounds(&self) -> Option<Bounds> {
        match self {
            Self::Moving { current, .. } | Self::Resizing { current, .. } => Some(*current),
            _ => None,
        }
    }

    pub fn roundness(&self) -> Option<f32> {
        match self {
            Self::Rounding { current, .. } => Some(*current),
            _ => None,
        }
    }

    pub fn current(&self) -> Option<Bounds> {
        match self {
            Self::PendingMove { bounds, .. } => Some(*bounds),
            Self::Moving { current, .. } | Self::Resizing { current, .. } => Some(*current),
            _ => None,
        }
    }
    pub fn update(&mut self, p: Point, view: &mut CanvasView, targets: &SnapTargets<'_>) {
        let (zoom, slide) = (view.zoom, view.slide);
        let tolerance = SNAP_DISTANCE / zoom;
        let delta = |start: Point| Point::new((p.x - start.x) / zoom, (p.y - start.y) / zoom);
        let moved = |start, bounds| {
            move_bounds(
                bounds,
                snap_move_delta(bounds, delta(start), slide, targets, tolerance),
            )
        };
        match self.clone() {
            Self::PendingMove { start, bounds } if (p.x - start.x).hypot(p.y - start.y) >= 3. => {
                *self = Self::Moving {
                    start,
                    bounds,
                    current: moved(start, bounds),
                };
            }
            Self::Moving { start, bounds, .. } => {
                *self = Self::Moving {
                    start,
                    bounds,
                    current: moved(start, bounds),
                };
            }
            Self::Resizing {
                start,
                bounds,
                handle,
                ..
            } => {
                let delta =
                    snap_resize_delta(bounds, handle, delta(start), slide, targets, tolerance);
                *self = Self::Resizing {
                    start,
                    bounds,
                    handle,
                    current: resize_bounds(bounds, handle, delta),
                };
            }
            Self::Rounding {
                start,
                original,
                travel,
                ..
            } => {
                let current = (original + (p.x - start.x) / travel).clamp(0., 1.);
                *self = Self::Rounding {
                    start,
                    original,
                    current,
                    travel,
                };
            }
            Self::Panning { start, pan } => {
                let d = p.minus(start);
                view.pan = Point::new(pan.x + d.x, pan.y + d.y);
                view.clamp_pan();
            }
            _ => {}
        }
    }
    pub fn finish(&mut self) -> Option<(Bounds, bool)> {
        match std::mem::take(self) {
            Self::Moving { current, .. } => Some((current, false)),
            Self::Resizing { current, .. } => Some((current, true)),
            _ => None,
        }
    }
}

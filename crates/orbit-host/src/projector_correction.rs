//! Strict, software-only per-output projector correction settings and math.
//!
//! Blend behavior is an Orbit policy: linear uses `t`, quadratic uses a symmetric
//! piecewise quadratic ease-in/out,
//! and cubic uses smoothstep `t²(3 - 2t)`. The edge blend is raised to
//! `1 / blendGamma`; this does not claim to model a projector's physical or
//! optical response.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::native_media_effects::for_each_row;

const CONVEXITY_THRESHOLD: f64 = 1.0e-6;
const NUMERICAL_EPSILON: f64 = 1.0e-12;
/// Positions are computed in groups, so the compiler can use vector instructions.
const POSITION_GROUP: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    Linear,
    Quadratic,
    Cubic,
}

impl BlendMode {
    fn curve(self, amount: f64) -> f64 {
        match self {
            Self::Linear => amount,
            Self::Quadratic if amount < 0.5 => 2.0 * amount * amount,
            Self::Quadratic => 1.0 - 2.0 * (1.0 - amount) * (1.0 - amount),
            Self::Cubic => amount * amount * (3.0 - 2.0 * amount),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectorCorrection {
    pub edges: EdgeFractions,
    pub blend_mode: BlendMode,
    pub blend_gamma: f64,
    pub gain: RgbGain,
    pub black_level: f64,
    pub corners: ProjectorCorners,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<crate::output_layout::OutputColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_curves: Option<[Option<crate::output_layout::BlendCurve>; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EdgeFractions {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RgbGain {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectorCorners {
    pub top_left: Point,
    pub top_right: Point,
    pub bottom_right: Point,
    pub bottom_left: Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl ProjectorCorrection {
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("left", self.edges.left),
            ("right", self.edges.right),
            ("top", self.edges.top),
            ("bottom", self.edges.bottom),
        ] {
            validate_range(value, 0.0, 0.5, &format!("Edge {name}"))?;
        }
        if self.edges.left + self.edges.right >= 1.0 {
            return Err(
                "Projector correction left and right edge widths must sum to less than 1.".into(),
            );
        }
        if self.edges.top + self.edges.bottom >= 1.0 {
            return Err(
                "Projector correction top and bottom edge widths must sum to less than 1.".into(),
            );
        }
        validate_range(
            self.blend_gamma,
            0.1,
            5.0,
            "Projector correction blendGamma",
        )?;
        for (name, value) in [
            ("red", self.gain.red),
            ("green", self.gain.green),
            ("blue", self.gain.blue),
        ] {
            validate_range(
                value,
                0.0,
                2.0,
                &format!("Projector correction gain.{name}"),
            )?;
        }
        validate_range(
            self.black_level,
            0.0,
            0.5,
            "Projector correction blackLevel",
        )?;
        if let Some(color) = self.color {
            color.validate()?;
        }
        if let Some(curves) = self.edge_curves {
            for curve in curves.into_iter().flatten() {
                curve.validate()?;
            }
        }
        self.corners.validate()
    }

    fn edge_weight(&self, distance: f64, edge: f64, index: usize) -> f64 {
        if edge == 0.0 {
            1.0
        } else if let Some(curve) = self.edge_curves.and_then(|curves| curves[index]) {
            curve.weight(distance / edge)
        } else {
            self.blend_mode
                .curve((distance / edge).clamp(0.0, 1.0))
                .powf(1.0 / self.blend_gamma)
        }
    }

    fn edge_weight_x(&self, x: f64) -> f64 {
        self.edge_weight(x, self.edges.left, 0) * self.edge_weight(1.0 - x, self.edges.right, 1)
    }

    fn edge_weight_y(&self, y: f64) -> f64 {
        self.edge_weight(y, self.edges.top, 2) * self.edge_weight(1.0 - y, self.edges.bottom, 3)
    }

    /// Warps and recolors a straight-alpha BGRA picture. Pixels outside the corners stay transparent.
    pub fn apply(
        &self,
        source: Cow<'_, [u8]>,
        width: usize,
        height: usize,
    ) -> Result<Vec<u8>, String> {
        self.validate()?;
        if width == 0 || height == 0 || source.len() != width * height * 4 {
            return Err("Projector correction frame buffer has an invalid size.".into());
        }
        let levels = self.levels();
        let bytes = levels.map(|channel| channel.map(|level| (level + 0.5) as u8));
        let edges = self.edges;
        let weights = (edges.left + edges.right + edges.top + edges.bottom > 0.0).then(|| {
            let centre = |index: usize, size: usize| (index as f64 + 0.5) / size as f64;
            let horizontal: Vec<f32> = (0..width)
                .map(|x| self.edge_weight_x(centre(x, width)) as f32)
                .collect();
            let vertical: Vec<f32> = (0..height)
                .map(|y| self.edge_weight_y(centre(y, height)) as f32)
                .collect();
            (horizontal, vertical)
        });
        let recolor = |[blue, green, red, alpha]: [u8; 4], x: usize, y: usize| {
            if alpha == 0 {
                return [0; 4];
            }
            let color = [blue, green, red].map(usize::from);
            let [blue, green, red] = match &weights {
                None => std::array::from_fn(|channel| bytes[channel][color[channel]]),
                Some((horizontal, vertical)) => {
                    let weight = horizontal[x] * vertical[y];
                    // The cast limits the value to 255.
                    std::array::from_fn(|channel| {
                        (levels[channel][color[channel]] * weight + 0.5) as u8
                    })
                }
            };
            [blue, green, red, alpha]
        };
        if self.corners == crate::output_layout::neutral_corners() {
            // Every pixel stays in its place, so sampling would only return the same pixel.
            let mut pixels = source.into_owned();
            for_each_row(&mut pixels, width * 4, |y, row| {
                for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    *pixel = recolor(*pixel, x, y);
                }
            });
            return Ok(pixels);
        }
        let h = inverse_homography(self.corners)?;
        let source = source.as_chunks::<4>().0;
        // Source positions count in 1/256 of a pixel.
        let (right, bottom) = (((width - 1) * 256) as f32, ((height - 1) * 256) as f32);
        let mut pixels = vec![0_u8; source.len() * 4];
        for_each_row(&mut pixels, width * 4, |row, output| {
            let y = (row as f64 + 0.5) / height as f64;
            let columns = self.corners.columns(y, width);
            let start = columns.start;
            let Some(output) = output.as_chunks_mut::<4>().0.get_mut(columns) else {
                return;
            };
            // Within a row every term of the map is a line: a step per column and a value at column zero.
            let line = |x: f64, y_term: f64, constant: f64, scale: f64| {
                (
                    (x * scale / width as f64) as f32,
                    ((y_term * y + constant) * scale) as f32,
                )
            };
            let (u_step, u_start) = line(h[0], h[1], h[2], width as f64 * 256.0);
            let (v_step, v_start) = line(h[3], h[4], h[5], height as f64 * 256.0);
            let (depth_step, depth_start) = line(h[6], h[7], 1.0, 1.0);
            for (group, output) in output.chunks_mut(POSITION_GROUP).enumerate() {
                let first = (start + group * POSITION_GROUP) as f32 + 0.5;
                let mut positions = [[0_i32; POSITION_GROUP]; 2];
                let [lefts, tops] = &mut positions;
                for (index, (left, top)) in lefts.iter_mut().zip(tops).enumerate() {
                    let x = first + index as f32;
                    let scale = 1.0 / (depth_step * x + depth_start);
                    let u = (u_step * x + u_start) * scale - 128.0;
                    let v = (v_step * x + v_start) * scale - 128.0;
                    *left = (u.max(0.0).min(right) + 0.5) as i32;
                    *top = (v.max(0.0).min(bottom) + 0.5) as i32;
                }
                for (index, pixel) in output.iter_mut().enumerate() {
                    let (left, top) = (positions[0][index] as usize, positions[1][index] as usize);
                    let (x0, y0) = (left >> 8, top >> 8);
                    let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
                    let at = |x: usize, y: usize| u32::from_le_bytes(source[y * width + x]);
                    let sampled = blend_four(
                        [at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1)],
                        (left & 255) as u32,
                        (top & 255) as u32,
                    );
                    *pixel = recolor(sampled, (left + 128) >> 8, (top + 128) >> 8);
                }
            }
        });
        Ok(pixels)
    }

    /// The corrected level, from 0 to 255 and beyond, of every encoded blue, green and red value.
    fn levels(&self) -> [[f32; 256]; 3] {
        let gains = [self.gain.blue, self.gain.green, self.gain.red];
        std::array::from_fn(|channel| {
            std::array::from_fn(|value| {
                let value = value as f64 / 255.0;
                let value = self
                    .color
                    .map_or(value, |color| color.apply(value, channel));
                ((value * gains[channel] + self.black_level) * 255.0) as f32
            })
        })
    }
}

impl ProjectorCorners {
    pub fn points(self) -> [Point; 4] {
        [
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ]
    }

    /// The pixels of one output row whose centres lie inside the quadrilateral.
    fn columns(self, y: f64, width: usize) -> std::ops::Range<usize> {
        let points = self.points();
        let (mut start, mut end) = (0, width);
        for index in 0..4 {
            let (a, b) = (points[index], points[(index + 1) % 4]);
            let first = cross(
                a,
                b,
                Point {
                    x: 0.5 / width as f64,
                    y,
                },
            ) + NUMERICAL_EPSILON;
            let step = -(b.y - a.y) / width as f64;
            if step > 0.0 {
                start = start.max((-first / step).ceil().max(0.0) as usize);
            } else if step < 0.0 {
                end = end.min((-first / step + 1.0).floor().max(0.0) as usize);
            } else if first < 0.0 {
                return 0..0;
            }
        }
        start..end
    }

    pub fn validate(&self) -> Result<(), String> {
        let points = self.points();
        for (index, point) in points.iter().enumerate() {
            validate_range(point.x, -1.0, 2.0, &format!("Projector corner {index} x"))?;
            validate_range(point.y, -1.0, 2.0, &format!("Projector corner {index} y"))?;
        }
        for index in 0..4 {
            let a = points[index];
            let b = points[(index + 1) % 4];
            let c = points[(index + 2) % 4];
            if cross(a, b, c) <= CONVEXITY_THRESHOLD {
                return Err(
                    "Projector correction corners must form a strictly convex clockwise quadrilateral.".into(),
                );
            }
        }
        let area_twice = points
            .iter()
            .enumerate()
            .map(|(index, point)| {
                let next = points[(index + 1) % 4];
                point.x * next.y - next.x * point.y
            })
            .sum::<f64>();
        if !area_twice.is_finite() || area_twice <= CONVEXITY_THRESHOLD {
            return Err("Projector correction corners must have a nonzero clockwise area.".into());
        }
        Ok(())
    }
}

/// Parse the optional screen/scene field and validate numeric ranges and geometry.
pub fn parse_optional(value: Option<&Value>) -> Result<Option<ProjectorCorrection>, String> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let correction: ProjectorCorrection = serde_json::from_value(value.clone())
        .map_err(|error| format!("Projector correction is invalid: {error}"))?;
    correction.validate()?;
    Ok(Some(correction))
}

fn validate_range(value: f64, min: f64, max: f64, field: &str) -> Result<(), String> {
    if !value.is_finite() || !(min..=max).contains(&value) {
        return Err(format!(
            "{field} must be a finite number between {min} and {max}."
        ));
    }
    Ok(())
}

fn cross(a: Point, b: Point, c: Point) -> f64 {
    (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x)
}

/// Mixes a square of straight-alpha pixels; `x` and `y` are the position in it, in 1/256.
#[inline(always)]
fn blend_four(square: [u32; 4], x: u32, y: u32) -> [u8; 4] {
    let both = (x * y + 128) >> 8;
    let weights = [256 + both - x - y, x - both, y - both, both];
    if square[0] & square[1] & square[2] & square[3] >= 0xff00_0000 {
        // Four 16-bit lanes hold one channel each. The weights sum to 256, so no lane overflows.
        let weighted = |index: usize| {
            let pixel = u64::from(square[index]);
            ((pixel & 0x00ff_00ff) | ((pixel & 0xff00_ff00) << 24)) * u64::from(weights[index])
        };
        let lanes = weighted(0) + weighted(1) + weighted(2) + weighted(3) + 0x0080_0080_0080_0080;
        let lanes = (lanes >> 8) & 0x00ff_00ff_00ff_00ff;
        return ((lanes | (lanes >> 24)) as u32).to_le_bytes();
    }
    let square = square.map(|pixel| pixel.to_le_bytes().map(u32::from));
    let coverage: [u32; 4] = std::array::from_fn(|index| square[index][3] * weights[index]);
    let alpha: u32 = coverage.iter().sum();
    if alpha == 0 {
        return [0; 4];
    }
    std::array::from_fn(|channel| {
        if channel == 3 {
            return ((alpha + 128) >> 8) as u8;
        }
        let sum: u32 = (0..4)
            .map(|index| square[index][channel] * coverage[index])
            .sum();
        ((sum + alpha / 2) / alpha) as u8
    })
}

/// Coefficients of the perspective map from output coordinates to the source rectangle.
fn inverse_homography(corners: ProjectorCorners) -> Result<[f64; 8], String> {
    let destinations = corners.points();
    let sources = [
        Point { x: 0.0, y: 0.0 },
        Point { x: 1.0, y: 0.0 },
        Point { x: 1.0, y: 1.0 },
        Point { x: 0.0, y: 1.0 },
    ];
    let mut matrix = [[0.0; 9]; 8];
    for index in 0..4 {
        let Point { x, y } = destinations[index];
        let Point { x: u, y: v } = sources[index];
        let row = index * 2;
        matrix[row] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        matrix[row + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    solve_8x8(matrix).ok_or_else(|| {
        "Projector correction corners produce a degenerate perspective transform.".to_string()
    })
}

fn solve_8x8(mut matrix: [[f64; 9]; 8]) -> Option<[f64; 8]> {
    for column in 0..8 {
        let pivot = (column..8).max_by(|left, right| {
            matrix[*left][column]
                .abs()
                .total_cmp(&matrix[*right][column].abs())
        })?;
        if matrix[pivot][column].abs() <= NUMERICAL_EPSILON {
            return None;
        }
        matrix.swap(column, pivot);
        let divisor = matrix[column][column];
        for cell in &mut matrix[column][column..] {
            *cell /= divisor;
        }
        let pivot_row = matrix[column];
        for (index, row) in matrix.iter_mut().enumerate() {
            if index == column {
                continue;
            }
            let factor = row[column];
            for (cell, pivot) in row[column..].iter_mut().zip(&pivot_row[column..]) {
                *cell -= factor * pivot;
            }
        }
    }
    let mut result = [0.0; 8];
    for row in 0..8 {
        result[row] = matrix[row][8];
        if !result[row].is_finite() {
            return None;
        }
    }
    Some(result)
}

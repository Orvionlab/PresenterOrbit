use crate::native_transitions::{TransitionKind, TransitionSpec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEffect {
    Mask,
    Blur,
    RandomBlur,
    Fade,
    ZoomBlur,
    Zoom,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Grouping {
    Character,
    Word,
    Line,
    All,
}

pub(crate) type GroupKey = [usize; 3];

impl Grouping {
    pub(crate) fn words(self, text: &str) -> Vec<usize> {
        if self != Self::Word {
            return Vec::new();
        }
        text.split_whitespace()
            .map(|word| word.as_ptr() as usize - text.as_ptr() as usize)
            .collect()
    }

    pub(crate) fn key(self, block: usize, line: usize, byte: usize, words: &[usize]) -> GroupKey {
        match self {
            Self::Character => [block, line, byte],
            Self::Word => [block, line, words.partition_point(|start| *start <= byte)],
            Self::Line => [block, line, 0],
            Self::All => [0; 3],
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TextAnimation {
    effect: TextEffect,
    pub(crate) grouping: Grouping,
    side: (f32, f32),
    motion: u8,
    strength: f32,
    progress: f32,
}

pub(crate) struct RevealFrame {
    pub opacity: f32,
    pub scale: f32,
    pub shift_y: f32,
    pub blur: usize,
    pub mask: Option<((f32, f32), f32)>,
}

impl TextAnimation {
    pub(crate) fn visible_progress(self) -> f32 {
        self.progress
    }

    pub(crate) fn from_transition(
        spec: &TransitionSpec,
        progress: f32,
        outgoing: bool,
    ) -> Option<Self> {
        let TransitionKind::TextReveal(effect) = spec.kind else {
            return None;
        };
        let variable = |key| {
            spec.variables
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, v)| v[0] as u8)
        };
        let grouping = match variable("grouping")? {
            1 => Grouping::Character,
            2 => Grouping::Word,
            4 => Grouping::Line,
            8 => Grouping::All,
            _ => return None,
        };
        let strength = match variable("motionStyle") {
            Some(1) => 0.08,
            Some(4) => 0.28,
            _ => 0.16,
        };
        Some(Self {
            effect,
            grouping,
            side: (spec.side.0 as f32, spec.side.1 as f32),
            motion: variable("motion").unwrap_or(1),
            strength,
            progress: if outgoing { 1.0 - progress } else { progress },
        })
    }

    pub(crate) fn order(
        self,
        [block, line, _]: GroupKey,
        (x, y): (i32, i32),
        center_x: i32,
        index: usize,
    ) -> (i32, usize, usize, i64) {
        if self.effect == TextEffect::RandomBlur {
            // A stable permutation keeps the reveal order fixed between frames.
            let bits = (index as u32).wrapping_mul(0x9e3779b9).rotate_left(11);
            return (0, 0, 0, i64::from(bits));
        }
        let (sx, sy) = self.side;
        match (sx, sy) {
            (0.0, 0.0) if matches!(self.effect, TextEffect::Fade | TextEffect::Blur) => {
                (0, block, line, (i64::from(x) - i64::from(center_x)).abs())
            }
            (0.0, sy) if sy != 0.0 => (if sy > 0.0 { -y } else { y }, block, line, i64::from(x)),
            _ => (
                0,
                block,
                line,
                if sx > 0.0 {
                    -i64::from(x)
                } else {
                    i64::from(x)
                },
            ),
        }
    }

    pub(crate) fn frame(self, rank: usize, count: usize, font_size: f32) -> RevealFrame {
        let overlap = match self.grouping {
            Grouping::Character => {
                if matches!(
                    self.effect,
                    TextEffect::Blur | TextEffect::RandomBlur | TextEffect::Fade
                ) {
                    20
                } else {
                    30
                }
            }
            Grouping::Word => 3,
            Grouping::Line => 1,
            Grouping::All => 0,
        };
        let span = (overlap + 1).min(count).max(1) as f32;
        let progress = ((self.progress * (count.saturating_sub(1) as f32 + span) - rank as f32)
            / span)
            .clamp(0.0, 1.0);
        let eased = progress * progress * (3.0 - 2.0 * progress);
        let motion = (std::f32::consts::PI * eased).sin().max(0.0) * self.strength;
        let zoom = if matches!(self.effect, TextEffect::Zoom | TextEffect::ZoomBlur) {
            0.55 + 0.45 * eased
        } else {
            1.0
        };
        RevealFrame {
            opacity: if self.effect == TextEffect::Mask && progress > 0.0 {
                1.0
            } else {
                eased
            },
            scale: zoom
                * match self.motion {
                    2 => 1.0 + motion,
                    4 => 1.0 - motion,
                    _ => 1.0,
                },
            shift_y: font_size
                * motion
                * match self.motion {
                    8 => -1.0,
                    16 => 1.0,
                    _ => 0.0,
                },
            blur: if matches!(
                self.effect,
                TextEffect::Blur | TextEffect::RandomBlur | TextEffect::ZoomBlur
            ) {
                (font_size * (1.0 - eased) * 0.15).round().clamp(0.0, 16.0) as usize
            } else {
                0
            },
            mask: (self.effect == TextEffect::Mask && progress < 1.0).then_some((self.side, eased)),
        }
    }
}

impl RevealFrame {
    pub(crate) fn coverage(&self, x: f32, y: f32) -> f32 {
        let Some(((side_x, side_y), front)) = self.mask else {
            return self.opacity;
        };
        let distance = if side_x == 0.0 && side_y == 0.0 {
            (2.0 * x - 1.0).abs()
        } else {
            let along_x = if side_x < 0.0 { x } else { 1.0 - x };
            let along_y = if side_y < 0.0 { y } else { 1.0 - y };
            (along_x * side_x.abs() + along_y * side_y.abs()) / (side_x.abs() + side_y.abs())
        };
        ((front - distance) * 64.0 + 0.5).clamp(0.0, 1.0) * self.opacity
    }
}

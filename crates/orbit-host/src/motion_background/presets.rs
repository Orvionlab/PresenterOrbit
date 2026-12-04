// Presets and palettes adapted from Peek MBG Designer v0.2.1 on 2026-12-04.
// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later
// See PEEK-NOTICES.txt.

use super::{Design, Finish, Look, Style};

pub const LOOKS: [(Look, &str, [&str; 2]); 19] = [
    (Look::Wave, "wave", ["shapeAmount", "textureAmount"]),
    (Look::Aurora, "aurora", ["curtainHeight", "streaks"]),
    (Look::Ripple, "ripple", ["rippleSpacing", "rippleCenter"]),
    (Look::Grid, "grid", ["gridSpread", "gridCrossfade"]),
    (Look::Flow, "flow", ["gloss", "ribbons"]),
    (Look::Mesh, "mesh", ["sharpness", "edgeFade"]),
    (Look::Rays, "rays", ["haloRing", "sourceHeight"]),
    (Look::Lines, "lines", ["lineCount", "spread"]),
    (Look::Bokeh, "bokeh", ["lightSize", "rim"]),
    (Look::Smoke, "smoke", ["highlights", "topLight"]),
    (Look::Orb, "orb", ["size", "glowReach"]),
    (Look::Cross, "cross", ["size", "glowReach"]),
    (Look::Bands, "bands", ["size", "bandCount"]),
    (Look::Vortex, "vortex", ["arms", "twist"]),
    (Look::Sphere, "sphere", ["dotDensity", "dotSize"]),
    (Look::Pools, "pools", ["coverage", "glow"]),
    (Look::Beams, "beams", ["beamCount", "beamLength"]),
    (Look::Chrome, "chrome", ["gloss", "iridescence"]),
    (Look::Horizon, "horizon", ["height", "glowReach"]),
];

pub const FINISHES: [(Finish, &str); 11] = [
    (Finish::None, "noFinish"),
    (Finish::Reeded, "reeded"),
    (Finish::Halftone, "halftone"),
    (Finish::Mosaic, "mosaic"),
    (Finish::Prism, "prism"),
    (Finish::Ripple, "rippleFinish"),
    (Finish::Blinds, "blinds"),
    (Finish::Frosted, "frosted"),
    (Finish::Bloom, "bloom"),
    (Finish::Mirror, "mirror"),
    (Finish::Panels, "panels"),
];

pub const PALETTES: [(&str, [&str; 5]); 20] = [
    (
        "deepSea",
        ["#020611", "#06213f", "#0b6e8f", "#38c6c0", "#d8fff3"],
    ),
    (
        "ember",
        ["#080201", "#2a0602", "#a3260b", "#f2701d", "#ffd59a"],
    ),
    (
        "lavender",
        ["#07040f", "#1d1040", "#6b4bb8", "#c79bf2", "#fbe9ff"],
    ),
    (
        "northern",
        ["#01060a", "#063b2a", "#11a36f", "#5ef0c0", "#c9b6ff"],
    ),
    (
        "goldHour",
        ["#070401", "#2b1a05", "#9b6a14", "#e8b649", "#fff4d1"],
    ),
    (
        "rose",
        ["#0a0207", "#3a0b24", "#b8336a", "#f28fb4", "#ffe3ee"],
    ),
    (
        "midnight",
        ["#02030a", "#0a0f2e", "#24348f", "#5a7bea", "#cfe0ff"],
    ),
    (
        "mono",
        ["#000000", "#111111", "#555555", "#aaaaaa", "#f2f2f2"],
    ),
    (
        "sunrise",
        ["#0b0310", "#3b0f4f", "#d1406a", "#f7a35c", "#fff1c1"],
    ),
    (
        "glacier",
        ["#03080d", "#0c2233", "#4f8fb3", "#a9d8ea", "#ffffff"],
    ),
    (
        "olive",
        ["#050602", "#1b2108", "#5c6b1f", "#b2bf5a", "#f1f4d0"],
    ),
    (
        "crimson",
        ["#050001", "#1a0005", "#6e0015", "#d1213d", "#ff9aa6"],
    ),
    (
        "copper",
        ["#050201", "#1f0c04", "#7a3814", "#c9773b", "#f6c79a"],
    ),
    (
        "cobalt",
        ["#01020a", "#030a2b", "#0f2fa8", "#3d6ff2", "#c4d6ff"],
    ),
    (
        "oxblood",
        ["#040001", "#140203", "#4d0a10", "#9b1c24", "#e8857a"],
    ),
    (
        "saffron",
        ["#060300", "#241303", "#8a4d07", "#e3992a", "#ffe2a3"],
    ),
    (
        "jade",
        ["#010504", "#031a14", "#0c5c45", "#2fae86", "#b9f0d8"],
    ),
    (
        "plum",
        ["#050107", "#1a0620", "#55165f", "#a347a8", "#f0c2ec"],
    ),
    (
        "steel",
        ["#020304", "#0b0f14", "#3a4652", "#8e9aa6", "#eef2f5"],
    ),
    (
        "violetNight",
        ["#02010a", "#0d0626", "#3a1d8f", "#7d5cf0", "#ddd2ff"],
    ),
];

struct LookDefaults {
    scale: f32,
    detail: f32,
    warp: f32,
    movement: f32,
    intensity: f32,
    softness: f32,
    shape: f32,
    texture: f32,
}

impl LookDefaults {
    fn new([scale, detail, warp, movement, intensity, softness, shape, texture]: [f32; 8]) -> Self {
        Self {
            scale,
            detail,
            warp,
            movement,
            intensity,
            softness,
            shape,
            texture,
        }
    }

    fn for_look(look: Look) -> Self {
        Self::new(match look {
            Look::Aurora => [1.0, 4.0, 0.6, 0.5, 1.1, 0.5, 0.6, 0.5],
            Look::Flow => [2.0, 3.0, 0.6, 0.4, 1.0, 0.6, 0.4, 0.2],
            Look::Mesh => [1.0, 3.0, 0.5, 0.6, 1.0, 0.5, 0.3, 0.2],
            Look::Rays => [1.0, 4.0, 0.6, 0.5, 1.0, 0.4, 0.4, 0.75],
            Look::Lines => [1.0, 3.0, 0.6, 0.5, 0.8, 0.3, 0.5, 0.45],
            Look::Bokeh => [1.0, 3.0, 0.55, 0.4, 0.9, 0.5, 0.35, 0.4],
            Look::Smoke => [1.0, 5.0, 0.6, 0.45, 0.9, 0.4, 0.4, 0.5],
            Look::Orb => [1.0, 4.0, 0.5, 0.5, 1.0, 0.4, 0.55, 0.5],
            Look::Cross => [1.0, 3.0, 0.3, 0.5, 1.0, 0.4, 0.5, 0.5],
            Look::Bands => [1.0, 3.0, 0.3, 0.5, 1.0, 0.45, 0.55, 0.4],
            Look::Vortex => [1.0, 3.0, 0.4, 0.5, 1.0, 0.5, 0.3, 0.4],
            Look::Sphere => [1.0, 3.0, 0.3, 0.5, 1.0, 0.3, 0.5, 0.35],
            Look::Pools => [1.0, 4.0, 0.5, 0.45, 1.0, 0.25, 0.4, 0.4],
            Look::Beams => [1.0, 3.0, 0.5, 0.5, 1.0, 0.5, 0.5, 0.6],
            Look::Chrome => [1.9, 2.0, 0.6, 0.1, 1.0, 0.4, 0.75, 0.3],
            Look::Horizon => [1.0, 3.0, 0.4, 0.3, 1.0, 0.4, 0.25, 0.4],
            _ => [1.0, 1.0, 0.45, 1.0, 0.85, 0.25, 0.5, 0.5],
        })
    }
}

pub struct Preset {
    pub key: &'static str,
    look: Look,
    colors: [&'static str; 5],
    customize: fn(&mut Design, &mut Style),
}

impl Preset {
    pub fn design(&self) -> Design {
        let defaults = LookDefaults::for_look(self.look);
        let mut design = Design {
            intensity: defaults.intensity,
            ..Design::default()
        };
        apply_palette(&mut design, self.colors);
        let mut style = Style {
            look: self.look,
            scale: defaults.scale,
            detail: defaults.detail,
            warp: defaults.warp,
            movement: defaults.movement,
            softness: defaults.softness,
            loop_seconds: 10.0,
            variation: 1.3,
            grain: 0.15,
            vignette: 0.4,
            ..Default::default()
        };
        style.effects.shape = defaults.shape;
        style.effects.texture = defaults.texture;
        (self.customize)(&mut design, &mut style);
        design.style = Some(style);
        design
    }
}

pub fn apply_palette(design: &mut Design, [base, low, mid, high, light]: [&str; 5]) {
    design.dark_color = base.into();
    design.mid_colors = Some([low.into(), mid.into(), high.into()]);
    design.light_color = light.into();
}

pub fn enable_color_stops(design: &mut Design) {
    if design.mid_colors.is_some() {
        return;
    }
    let base = super::color_channels(&design.dark_color);
    let light = super::color_channels(&design.light_color);
    if let (Ok(base), Ok(light)) = (base, light) {
        design.mid_colors = Some(std::array::from_fn(|i| {
            let channel = |c: usize| {
                (u16::from(base[c]) * (3 - i as u16) + u16::from(light[c]) * (i as u16 + 1)) / 4
            };
            format!("#{:02x}{:02x}{:02x}", channel(2), channel(1), channel(0))
        }));
    }
}

pub fn random_design(seed: [u8; 16]) -> Design {
    let look = LOOKS[usize::from(seed[0]) % LOOKS.len()].0;
    let mut design = Design::preset(look);
    apply_palette(
        &mut design,
        PALETTES[usize::from(seed[1]) % PALETTES.len()].1,
    );
    let unit = |index: usize| f32::from(seed[index]) / 255.0;
    design.style = Some(Style {
        scale: 0.8 + unit(3) * 1.4,
        detail: 1.5 + unit(4) * 2.0,
        variation: unit(5) * 50.0,
        movement: 0.35 + unit(6) * 0.6,
        glow: unit(7) * 0.48,
        effects: super::Effects {
            finish: FINISHES[usize::from(seed[2]) % FINISHES.len()].0,
            space: unit(8) * 0.7,
            shape: unit(9),
            texture: unit(10),
            ..Default::default()
        },
        ..design.style()
    });
    design
}

const fn preset(
    key: &'static str,
    look: Look,
    colors: [&'static str; 5],
    customize: fn(&mut Design, &mut Style),
) -> Preset {
    Preset {
        key,
        look,
        colors,
        customize,
    }
}

pub const GALLERY: [Preset; 29] = [
    preset("silkDeepSea", Look::Flow, PALETTES[0].1, |_, style| {
        style.effects.shape = 0.5;
        style.effects.texture = 0.15;
    }),
    preset("chromeRose", Look::Flow, PALETTES[5].1, |_, style| {
        style.warp = 0.7;
        style.softness = 0.45;
        style.effects.shape = 0.8;
        style.effects.texture = 0.45;
        style.variation = 4.2;
    }),
    preset("northernLights", Look::Aurora, PALETTES[3].1, |_, style| {
        style.variation = 2.1;
    }),
    preset("lilacFlutes", Look::Mesh, PALETTES[2].1, |_, style| {
        style.effects.finish = Finish::Reeded;
        style.effects.finish_amount = 0.8;
        style.effects.finish_size = 0.3;
    }),
    preset("goldenRays", Look::Rays, PALETTES[4].1, |_, style| {
        style.effects.shape = 0.35;
    }),
    preset("lineTide", Look::Lines, PALETTES[6].1, |_, style| {
        style.warp = 0.8;
        style.effects.shape = 0.7;
    }),
    preset("warmBokeh", Look::Bokeh, PALETTES[1].1, |_, style| {
        style.effects.shape = 0.3;
    }),
    preset("morningHaze", Look::Smoke, PALETTES[9].1, |_, style| {
        style.effects.texture = 0.8;
    }),
    preset("sunriseOrb", Look::Orb, PALETTES[8].1, |_, style| {
        style.effects.finish = Finish::Ripple;
        style.effects.finish_amount = 0.4;
        style.effects.finish_size = 0.3;
    }),
    preset("emberHalftone", Look::Smoke, PALETTES[1].1, |_, style| {
        style.effects.finish = Finish::Halftone;
        style.effects.shape = 0.8;
        style.effects.finish_amount = 1.0;
        style.effects.finish_size = 0.2;
    }),
    preset("crimsonPanels", Look::Flow, PALETTES[11].1, |_, style| {
        style.effects.finish = Finish::Blinds;
        style.effects.texture = 0.4;
        style.effects.finish_amount = 0.8;
        style.effects.finish_size = 0.5;
    }),
    preset("oliveMosaic", Look::Mesh, PALETTES[10].1, |_, style| {
        style.effects.finish = Finish::Mosaic;
        style.movement = 0.8;
        style.effects.finish_amount = 1.0;
        style.effects.finish_size = 0.25;
    }),
    preset("lightCross", Look::Cross, PALETTES[4].1, |_, style| {
        style.effects.finish = Finish::Reeded;
        style.effects.finish_amount = 0.5;
        style.effects.finish_size = 0.1;
        style.effects.space = 0.6;
    }),
    preset("cobaltBands", Look::Bands, PALETTES[13].1, |_, style| {
        style.effects.finish = Finish::Frosted;
        style.effects.finish_amount = 0.5;
        style.effects.finish_size = 0.3;
    }),
    preset("plumVortex", Look::Vortex, PALETTES[17].1, |_, style| {
        style.effects.space = 0.5;
    }),
    preset("jadeSphere", Look::Sphere, PALETTES[16].1, |_, _| {}),
    preset("saffronPools", Look::Pools, PALETTES[15].1, |_, style| {
        style.effects.space = 0.4;
        style.effects.space_size = 0.6;
    }),
    preset("copperBeams", Look::Beams, PALETTES[12].1, |_, style| {
        style.effects.finish = Finish::Bloom;
        style.effects.finish_size = 0.5;
    }),
    preset("quietSilk", Look::Flow, PALETTES[18].1, |design, style| {
        style.effects.finish = Finish::Frosted;
        style.scale = 2.6;
        style.warp = 0.4;
        design.intensity = 0.85;
        style.softness = 0.8;
        style.effects.shape = 0.9;
        style.effects.finish_size = 0.4;
        style.effects.space = 0.9;
        style.effects.space_size = 0.4;
    }),
    preset("oxbloodPanels", Look::Mesh, PALETTES[14].1, |_, style| {
        style.effects.finish = Finish::Panels;
        style.effects.finish_amount = 0.7;
        style.effects.finish_size = 0.4;
        style.effects.space = 0.5;
    }),
    preset("violetMirror", Look::Smoke, PALETTES[19].1, |_, style| {
        style.effects.finish = Finish::Mirror;
        style.effects.finish_amount = 1.0;
        style.effects.finish_size = 0.2;
        style.effects.space = 0.5;
    }),
    preset(
        "glowField",
        Look::Mesh,
        ["#010403", "#02100c", "#0b5c47", "#3fe0b0", "#d9c8ff"],
        |design, style| {
            style.warp = 0.4;
            style.movement = 0.35;
            design.intensity = 0.8;
            style.effects.shape = 0.25;
            style.effects.texture = 0.8;
            style.grain = 0.08;
            style.vignette = 0.6;
            style.effects.space = 0.85;
            style.effects.space_size = 0.45;
            style.effects.soften = 0.5;
            style.glow = 0.45;
            style.effects.glow_size = 0.6;
        },
    ),
    preset(
        "emberCross",
        Look::Cross,
        ["#040001", "#1a0203", "#6e0c12", "#d23a2c", "#fff0e8"],
        |design, style| {
            style.effects.finish = Finish::Reeded;
            design.intensity = 0.75;
            style.effects.finish_amount = 0.5;
            style.effects.finish_size = 0.08;
            style.effects.soften = 0.15;
            style.glow = 0.8;
            style.effects.glow_size = 0.75;
            style.effects.streak = 0.45;
        },
    ),
    preset(
        "liquidGold",
        Look::Chrome,
        ["#010100", "#040302", "#3a2508", "#b07d22", "#fff0c8"],
        |_, style| {
            style.effects.texture = 0.2;
            style.effects.soften = 0.05;
            style.glow = 0.3;
        },
    ),
    preset("silverChrome", Look::Chrome, PALETTES[18].1, |_, style| {
        style.effects.texture = 0.75;
        style.effects.soften = 0.05;
        style.glow = 0.25;
    }),
    preset(
        "cobaltHalo",
        Look::Bands,
        PALETTES[13].1,
        |design, style| {
            design.intensity = 0.9;
            style.angle = -8.0;
            style.effects.soften = 0.3;
            style.glow = 0.55;
        },
    ),
    preset("plumSwirl", Look::Vortex, PALETTES[17].1, |_, style| {
        style.effects.space = 0.4;
        style.effects.soften = 0.3;
        style.glow = 0.5;
    }),
    preset("emberHorizon", Look::Horizon, PALETTES[1].1, |_, style| {
        style.effects.soften = 0.4;
        style.glow = 0.4;
        style.effects.glow_size = 0.6;
    }),
    preset("blueHorizon", Look::Horizon, PALETTES[13].1, |_, style| {
        style.effects.finish = Finish::Halftone;
        style.effects.shape = 0.15;
        style.effects.finish_amount = 0.5;
        style.effects.finish_size = 0.1;
        style.effects.soften = 0.4;
        style.glow = 0.4;
    }),
];

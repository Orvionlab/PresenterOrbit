// Presets and palettes adapted from Peek MBG Designer v0.2.1 on 2026-12-04.
// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later
// See PEEK-NOTICES.txt.

use super::{Design, Finish, Layer, Look, Overlay, Style};

/// Every scene with its name and its shape and texture labels; an empty name marks a setting it ignores.
pub const LOOKS: [(Look, &str, [&str; 2]); 108] = [
    (Look::Lava, "lava", ["blobCount", "viscosity"]),
    (Look::Velvet, "velvet", ["folds", "opening"]),
    (Look::Candles, "candles", ["candleCount", "defocus"]),
    (Look::Bethlehem, "bethlehem", ["starSize", "skyGlow"]),
    (Look::Disco, "disco", ["ballSize", "tiles"]),
    (Look::Mountains, "mountains", ["height", "skyGlow"]),
    (Look::Ocean, "ocean", ["height", "waves"]),
    (Look::Window, "window", ["spread", "streaks"]),
    (Look::Silk, "lookFabric", ["detail", "flowStrength"]),
    (Look::Galaxy, "galaxy", ["arms", "twist"]),
    (Look::DanceFloor, "danceFloor", ["tiles", "glow"]),
    (Look::Pines, "pines", ["height", "skyGlow"]),
    (Look::Sunrise, "lookThreeCrosses", ["height", "skyGlow"]),
    (Look::Clouds, "clouds", ["coverage", "skyGlow"]),
    (Look::Cathedral, "cathedral", ["tiles", "glow"]),
    (Look::Fireworks, "fireworks", ["spread", "streaks"]),
    (Look::SnowVillage, "snowVillage", ["height", "skyGlow"]),
    (Look::Wave, "wave", ["shapeAmount", "textureAmount"]),
    (Look::Aurora, "aurora", ["waves", "width"]),
    (Look::Ripple, "ripple", ["rippleSpacing", "rippleCenter"]),
    (Look::Grid, "grid", ["gridSpread", "gridCrossfade"]),
    (Look::Flow, "flow", ["gloss", "ribbons"]),
    (Look::Mesh, "mesh", ["sharpness", "edgeFade"]),
    (Look::Rays, "rays", ["count", "reach"]),
    (Look::Lines, "lines", ["lineCount", "spread"]),
    (Look::Bokeh, "bokeh", ["lightSize", "rim"]),
    (Look::Smoke, "smoke", ["size", "curl"]),
    (Look::Orb, "orb", ["size", "glowReach"]),
    (Look::Cross, "cross", ["size", "glowReach"]),
    (Look::Bands, "bands", ["size", "bandCount"]),
    (Look::Vortex, "vortex", ["arms", "twist"]),
    (Look::Sphere, "sphere", ["dotDensity", "dotSize"]),
    (Look::Pools, "lookUnderwater", ["coverage", "glow"]),
    (Look::Beams, "beams", ["angle", "width"]),
    (Look::Chrome, "chrome", ["gloss", "iridescence"]),
    (Look::Horizon, "horizon", ["height", "glowReach"]),
    (Look::Drape, "lookDrape", ["waves", "sway"]),
    (Look::FlareWall, "lookFlareWall", ["height", "curve"]),
    (Look::Glow, "lookGlow", ["size", "spread"]),
    (Look::Spots, "lookSpots", ["width", "swing"]),
    (Look::Haze, "lookHaze", ["size", "density"]),
    (Look::Tubes, "lookTubes", ["count", "glow"]),
    (Look::Pass, "lookPass", ["width", "soft"]),
    (Look::LensStreaks, "lookLensStreaks", ["count", "length"]),
    (Look::Water, "lookWater", ["size", "ripple"]),
    (Look::Ink, "lookInk", ["size", "flowStrength"]),
    (Look::Marble, "lookMarble", ["size", "veins"]),
    (Look::Flame, "lookFlame", ["detail", "height"]),
    (Look::Molten, "lookMolten", ["size", "count"]),
    (Look::Cells, "lookCells", ["size", "scatter"]),
    (Look::Contours, "lookContours", ["lineCount", "detail"]),
    (Look::LavaRings, "lookLavaRings", ["size", "rings"]),
    (Look::WaveLines, "lookWaveLines", ["count", "waves"]),
    (Look::Ridges, "lookRidges", ["height", "detail"]),
    (Look::Ring, "lookRing", ["size", "thickness"]),
    (Look::Arches, "lookArches", ["lineCount", "thickness"]),
    (Look::LineGrid, "lookLineGrid", ["count", "thickness"]),
    (Look::Floor, "lookFloor", ["height", "glowReach"]),
    (Look::Chevrons, "lookChevrons", ["count", "thickness"]),
    (Look::Hex, "lookHex", ["count", ""]),
    (Look::TileWall, "lookTileWall", ["count", "contrast"]),
    (Look::Facets, "lookFacets", ["count", "contrast"]),
    (Look::Bars, "lookBars", ["count", "glow"]),
    (Look::Stripes, "lookStripes", ["count", "thickness"]),
    (Look::DotScreen, "lookDotScreen", ["dotDensity", "dotSize"]),
    (Look::Sunburst, "lookSunburst", ["count", "edgeFade"]),
    (Look::Weave, "lookWeave", ["count", ""]),
    (Look::Stained, "lookStained", ["count", "brightness"]),
    (Look::Wheel, "lookWheel", ["count", "glow"]),
    (Look::Spiral, "lookSpiral", ["arms", "twist"]),
    (Look::Slats, "lookSlats", ["count", "thickness"]),
    (Look::Squares, "lookSquares", ["count", "thickness"]),
    (Look::Mandala, "lookMandala", ["count", "thickness"]),
    (Look::WordWall, "lookWordWall", ["count", "variation"]),
    (Look::Marquee, "lookMarquee", ["size", ""]),
    (Look::TitleWords, "lookTitleWords", ["", ""]),
    (Look::WordRing, "lookWordRing", ["size", ""]),
    (Look::WordVortex, "lookWordVortex", ["count", ""]),
    (Look::StoryCrawl, "lookStoryCrawl", ["", ""]),
    (Look::VerseReveal, "lookVerseReveal", ["", ""]),
    (Look::Typewriter, "lookTypewriter", ["", ""]),
    (Look::WordRain, "lookWordRain", ["count", ""]),
    (Look::Fireflies, "lookFireflies", ["count", ""]),
    (Look::LightStreaks, "lookLightStreaks", ["count", ""]),
    (Look::Warp, "lookWarp", ["count", "streaks"]),
    (Look::StarTravel, "lookStarTravel", ["count", "streaks"]),
    (Look::MilkyWay, "lookMilkyWay", ["size", "glow"]),
    (
        Look::Constellations,
        "lookConstellations",
        ["count", "lineCount"],
    ),
    (Look::Nebula, "lookNebula", ["coverage", "glow"]),
    (
        Look::ShootingStars,
        "lookShootingStars",
        ["count", "streaks"],
    ),
    (Look::StarTrails, "lookStarTrails", ["count", "streaks"]),
    (Look::Leaves, "lookLeaves", ["count", ""]),
    (Look::Petals, "lookPetals", ["count", ""]),
    (Look::Lanterns, "lookLanterns", ["count", ""]),
    (Look::Flock, "lookFlock", ["count", ""]),
    (Look::SkyLight, "lookSkyLight", ["count", "skyGlow"]),
    (
        Look::BethlehemStar,
        "lookBethlehemStar",
        ["starSize", "beamLength"],
    ),
    (
        Look::AdventCandles,
        "lookAdventCandles",
        ["candleCount", "variation"],
    ),
    (Look::CandleRow, "lookCandleRow", ["candleCount", "height"]),
    (Look::EmptyTomb, "lookEmptyTomb", ["", "glowReach"]),
    (Look::Palms, "lookPalms", ["size", ""]),
    (
        Look::TonguesOfFire,
        "lookTonguesOfFire",
        ["count", "softness"],
    ),
    (Look::Crown, "lookCrown", ["size", "glow"]),
    (Look::TrinityKnot, "lookTrinityKnot", ["size", "ring"]),
    (Look::Tracery, "lookTracery", ["petals", "shimmer"]),
    (Look::PulseRings, "lookPulseRings", ["count", "thickness"]),
    (Look::WaveField, "lookWaveField", ["height", "glow"]),
    (Look::Speaker, "lookSpeaker", ["size", "rim"]),
];

pub const EFFECTS: [(Overlay, &str); 22] = [
    (Overlay::Snow, "fxSnow"),
    (Overlay::Dust, "fxDust"),
    (Overlay::Confetti, "fxConfetti"),
    (Overlay::Stars, "fxStars"),
    (Overlay::Rain, "fxRain"),
    (Overlay::Mist, "fxMist"),
    (Overlay::Spotlight, "fxSpotlight"),
    (Overlay::Sparks, "fxSparks"),
    (Overlay::Bubbles, "fxBubbles"),
    (Overlay::Beams, "fxBeams"),
    (Overlay::Shade, "fxShade"),
    (Overlay::Halo, "fxHalo"),
    (Overlay::Flare, "fxFlare"),
    (Overlay::Stripes, "fxStripes"),
    (Overlay::Rays, "fxRays"),
    (Overlay::Glitter, "fxGlitter"),
    (Overlay::Baubles, "fxBaubles"),
    (Overlay::StringLights, "fxStringLights"),
    (Overlay::AudioRing, "fxRing"),
    (Overlay::Equalizer, "fxEq"),
    (Overlay::Waveform, "fxWave"),
    (Overlay::PulseDots, "fxDots"),
];

/// Something an operator can add as a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    Scene(Look),
    Effect(Overlay),
}

impl Piece {
    pub fn key(self) -> &'static str {
        match self {
            Self::Scene(look) => LOOKS
                .iter()
                .find(|(l, ..)| *l == look)
                .map(|(_, key, _)| *key),
            Self::Effect(kind) => EFFECTS
                .iter()
                .find(|(k, _)| *k == kind)
                .map(|(_, key)| *key),
        }
        .unwrap_or_default()
    }

    pub fn hears_sound(self) -> bool {
        match self {
            Self::Scene(look) => look.hears_sound(),
            Self::Effect(kind) => matches!(
                kind,
                Overlay::AudioRing | Overlay::Equalizer | Overlay::Waveform | Overlay::PulseDots
            ),
        }
    }

    pub fn layer(self, design: &Design) -> Layer {
        match self {
            Self::Scene(look) => Layer::scene(look),
            Self::Effect(kind) => {
                let mut layer = Layer::new(
                    kind,
                    match kind {
                        Overlay::Shade => design.dark_color.clone(),
                        Overlay::Baubles => PALETTES[11].1[2].into(),
                        Overlay::StringLights => PALETTES[4].1[2].into(),
                        _ => design.light_color.clone(),
                    },
                );
                if self.hears_sound() {
                    layer.opacity = 1.;
                }
                layer
            }
        }
    }
}

pub const CATALOG: [(&str, &[Piece]); 9] = [
    (
        "lightLayers",
        &[
            Piece::Scene(Look::Drape),
            Piece::Scene(Look::FlareWall),
            Piece::Scene(Look::Beams),
            Piece::Scene(Look::Rays),
            Piece::Scene(Look::Glow),
            Piece::Scene(Look::Spots),
            Piece::Scene(Look::Horizon),
            Piece::Scene(Look::Haze),
            Piece::Scene(Look::Tubes),
            Piece::Scene(Look::Pass),
            Piece::Scene(Look::LensStreaks),
            Piece::Scene(Look::Orb),
            Piece::Scene(Look::Window),
            Piece::Scene(Look::Velvet),
            Piece::Scene(Look::Candles),
            Piece::Scene(Look::Disco),
            Piece::Effect(Overlay::Spotlight),
            Piece::Effect(Overlay::Flare),
            Piece::Effect(Overlay::Halo),
            Piece::Effect(Overlay::Shade),
        ],
    ),
    (
        "fluidLayers",
        &[
            Piece::Scene(Look::Silk),
            Piece::Scene(Look::Smoke),
            Piece::Scene(Look::Water),
            Piece::Scene(Look::Ink),
            Piece::Scene(Look::Marble),
            Piece::Scene(Look::Flame),
            Piece::Scene(Look::Aurora),
            Piece::Scene(Look::Molten),
            Piece::Scene(Look::LavaRings),
            Piece::Scene(Look::Lava),
            Piece::Scene(Look::Cells),
            Piece::Scene(Look::Contours),
            Piece::Scene(Look::WaveLines),
            Piece::Scene(Look::Lines),
            Piece::Scene(Look::Ridges),
            Piece::Scene(Look::Ripple),
            Piece::Scene(Look::Wave),
            Piece::Scene(Look::Flow),
            Piece::Scene(Look::Mesh),
            Piece::Scene(Look::Chrome),
        ],
    ),
    (
        "geometryLayers",
        &[
            Piece::Scene(Look::Cross),
            Piece::Scene(Look::Ring),
            Piece::Scene(Look::Arches),
            Piece::Scene(Look::LineGrid),
            Piece::Scene(Look::Floor),
            Piece::Scene(Look::Chevrons),
            Piece::Scene(Look::Hex),
            Piece::Scene(Look::TileWall),
            Piece::Scene(Look::Facets),
            Piece::Scene(Look::Bars),
            Piece::Scene(Look::Stripes),
            Piece::Scene(Look::DotScreen),
            Piece::Scene(Look::Sunburst),
            Piece::Scene(Look::Weave),
            Piece::Scene(Look::Stained),
            Piece::Scene(Look::Wheel),
            Piece::Scene(Look::Spiral),
            Piece::Scene(Look::Slats),
            Piece::Scene(Look::Squares),
            Piece::Scene(Look::Mandala),
            Piece::Scene(Look::Grid),
            Piece::Scene(Look::Sphere),
            Piece::Scene(Look::Bands),
            Piece::Scene(Look::Vortex),
            Piece::Scene(Look::DanceFloor),
        ],
    ),
    (
        "particlesLayers",
        &[
            Piece::Effect(Overlay::Stars),
            Piece::Effect(Overlay::Snow),
            Piece::Effect(Overlay::Sparks),
            Piece::Effect(Overlay::Dust),
            Piece::Scene(Look::Bokeh),
            Piece::Effect(Overlay::Bubbles),
            Piece::Effect(Overlay::Confetti),
            Piece::Effect(Overlay::Glitter),
            Piece::Scene(Look::Fireflies),
            Piece::Scene(Look::LightStreaks),
            Piece::Scene(Look::Warp),
            Piece::Effect(Overlay::Rain),
        ],
    ),
    (
        "spaceLayers",
        &[
            Piece::Scene(Look::StarTravel),
            Piece::Scene(Look::MilkyWay),
            Piece::Scene(Look::Constellations),
            Piece::Scene(Look::Nebula),
            Piece::Scene(Look::ShootingStars),
            Piece::Scene(Look::Galaxy),
            Piece::Scene(Look::StarTrails),
        ],
    ),
    (
        "natureLayers",
        &[
            Piece::Scene(Look::Ocean),
            Piece::Scene(Look::Clouds),
            Piece::Scene(Look::Mountains),
            Piece::Scene(Look::Leaves),
            Piece::Scene(Look::Petals),
            Piece::Scene(Look::Lanterns),
            Piece::Scene(Look::Flock),
            Piece::Scene(Look::Pools),
            Piece::Scene(Look::SkyLight),
            Piece::Scene(Look::Pines),
            Piece::Scene(Look::SnowVillage),
            Piece::Scene(Look::Fireworks),
            Piece::Effect(Overlay::Mist),
        ],
    ),
    (
        "symbolsLayers",
        &[
            Piece::Scene(Look::BethlehemStar),
            Piece::Scene(Look::AdventCandles),
            Piece::Scene(Look::CandleRow),
            Piece::Scene(Look::Sunrise),
            Piece::Scene(Look::EmptyTomb),
            Piece::Scene(Look::Palms),
            Piece::Scene(Look::TonguesOfFire),
            Piece::Scene(Look::Crown),
            Piece::Scene(Look::TrinityKnot),
            Piece::Scene(Look::Tracery),
            Piece::Scene(Look::Cathedral),
            Piece::Scene(Look::Bethlehem),
            Piece::Effect(Overlay::Baubles),
            Piece::Effect(Overlay::StringLights),
        ],
    ),
    (
        "soundLayers",
        &[
            Piece::Effect(Overlay::Waveform),
            Piece::Effect(Overlay::Equalizer),
            Piece::Effect(Overlay::AudioRing),
            Piece::Scene(Look::PulseRings),
            Piece::Scene(Look::WaveField),
            Piece::Scene(Look::Speaker),
            Piece::Effect(Overlay::PulseDots),
        ],
    ),
    (
        "wordsLayers",
        &[
            Piece::Scene(Look::WordWall),
            Piece::Scene(Look::Marquee),
            Piece::Scene(Look::TitleWords),
            Piece::Scene(Look::WordRing),
            Piece::Scene(Look::WordVortex),
            Piece::Scene(Look::StoryCrawl),
            Piece::Scene(Look::VerseReveal),
            Piece::Scene(Look::Typewriter),
            Piece::Scene(Look::WordRain),
        ],
    ),
];

type Collection = (Look, [(&'static str, usize, Overlay); 4]);
const COLLECTIONS: [Collection; 19] = [
    (
        Look::Mesh,
        [
            ("audioNeon", 23, Overlay::AudioRing),
            ("audioOcean", 0, Overlay::Equalizer),
            ("audioSilk", 24, Overlay::Waveform),
            ("audioGold", 26, Overlay::PulseDots),
        ],
    ),
    (
        Look::Bokeh,
        [
            ("christmasRuby", 15, Overlay::Baubles),
            ("christmasGold", 4, Overlay::StringLights),
            ("christmasFrost", 9, Overlay::Baubles),
            ("christmasPine", 25, Overlay::StringLights),
        ],
    ),
    (
        Look::Lava,
        [
            ("sceneLava0", 1, Overlay::Dust),
            ("sceneLava1", 23, Overlay::Dust),
            ("sceneLava2", 22, Overlay::Dust),
            ("sceneLava3", 24, Overlay::Dust),
        ],
    ),
    (
        Look::Velvet,
        [
            ("sceneVelvet0", 11, Overlay::Dust),
            ("sceneVelvet1", 14, Overlay::Dust),
            ("sceneVelvet2", 6, Overlay::Dust),
            ("sceneVelvet3", 15, Overlay::Dust),
        ],
    ),
    (
        Look::Candles,
        [
            ("sceneCandles0", 26, Overlay::Dust),
            ("sceneCandles1", 12, Overlay::Dust),
            ("sceneCandles2", 15, Overlay::Dust),
            ("sceneCandles3", 20, Overlay::Dust),
        ],
    ),
    (
        Look::Bethlehem,
        [
            ("sceneBethlehem0", 26, Overlay::Stars),
            ("sceneBethlehem1", 9, Overlay::Snow),
            ("sceneBethlehem2", 20, Overlay::Stars),
            ("sceneBethlehem3", 24, Overlay::Stars),
        ],
    ),
    (
        Look::Disco,
        [
            ("sceneDisco0", 18, Overlay::Dust),
            ("sceneDisco1", 24, Overlay::Dust),
            ("sceneDisco2", 4, Overlay::Dust),
            ("sceneDisco3", 23, Overlay::Dust),
        ],
    ),
    (
        Look::Mountains,
        [
            ("sceneMountains0", 21, Overlay::Mist),
            ("sceneMountains1", 20, Overlay::Dust),
            ("sceneMountains2", 25, Overlay::Mist),
            ("sceneMountains3", 6, Overlay::Stars),
        ],
    ),
    (
        Look::Ocean,
        [
            ("sceneOcean0", 22, Overlay::Dust),
            ("sceneOcean1", 9, Overlay::Dust),
            ("sceneOcean2", 20, Overlay::Dust),
            ("sceneOcean3", 6, Overlay::Stars),
        ],
    ),
    (
        Look::Window,
        [
            ("sceneWindow0", 21, Overlay::Dust),
            ("sceneWindow1", 6, Overlay::Dust),
            ("sceneWindow2", 12, Overlay::Dust),
            ("sceneWindow3", 20, Overlay::Dust),
        ],
    ),
    (
        Look::Silk,
        [
            ("sceneSilk0", 24, Overlay::Dust),
            ("sceneSilk1", 0, Overlay::Dust),
            ("sceneSilk2", 26, Overlay::Dust),
            ("sceneSilk3", 23, Overlay::Dust),
        ],
    ),
    (
        Look::Galaxy,
        [
            ("sceneGalaxy0", 24, Overlay::Stars),
            ("sceneGalaxy1", 6, Overlay::Stars),
            ("sceneGalaxy2", 23, Overlay::Stars),
            ("sceneGalaxy3", 22, Overlay::Stars),
        ],
    ),
    (
        Look::DanceFloor,
        [
            ("sceneDanceFloor0", 24, Overlay::Dust),
            ("sceneDanceFloor1", 23, Overlay::Dust),
            ("sceneDanceFloor2", 13, Overlay::Dust),
            ("sceneDanceFloor3", 22, Overlay::Dust),
        ],
    ),
    (
        Look::Pines,
        [
            ("scenePines0", 9, Overlay::Snow),
            ("scenePines1", 25, Overlay::Mist),
            ("scenePines2", 6, Overlay::Snow),
            ("scenePines3", 20, Overlay::Dust),
        ],
    ),
    (
        Look::Sunrise,
        [
            ("sceneSunrise0", 20, Overlay::Dust),
            ("sceneSunrise1", 26, Overlay::Dust),
            ("sceneSunrise2", 8, Overlay::Dust),
            ("sceneSunrise3", 21, Overlay::Dust),
        ],
    ),
    (
        Look::Clouds,
        [
            ("sceneClouds0", 9, Overlay::Dust),
            ("sceneClouds1", 20, Overlay::Dust),
            ("sceneClouds2", 21, Overlay::Dust),
            ("sceneClouds3", 24, Overlay::Stars),
        ],
    ),
    (
        Look::Cathedral,
        [
            ("sceneCathedral0", 20, Overlay::Dust),
            ("sceneCathedral1", 23, Overlay::Dust),
            ("sceneCathedral2", 26, Overlay::Dust),
            ("sceneCathedral3", 22, Overlay::Dust),
        ],
    ),
    (
        Look::Fireworks,
        [
            ("sceneFireworks0", 26, Overlay::Stars),
            ("sceneFireworks1", 23, Overlay::Stars),
            ("sceneFireworks2", 13, Overlay::Stars),
            ("sceneFireworks3", 22, Overlay::Stars),
        ],
    ),
    (
        Look::SnowVillage,
        [
            ("sceneSnowVillage0", 26, Overlay::Snow),
            ("sceneSnowVillage1", 6, Overlay::Snow),
            ("sceneSnowVillage2", 20, Overlay::Dust),
            ("sceneSnowVillage3", 9, Overlay::Snow),
        ],
    ),
];

/// One card in the gallery; its variants open in a list of their own.
pub struct Theme {
    pub key: &'static str,
    pub group: &'static str,
    pub variants: &'static [&'static str],
    /// The first variant with a shape that moves with the sound, and the height at which it clears the scene.
    pub music: Option<(&'static str, Overlay, f32)>,
}

impl Theme {
    pub fn keys(&self) -> impl Iterator<Item = &'static str> {
        self.variants
            .iter()
            .copied()
            .chain(self.music.map(|(key, ..)| key))
    }
}

pub static THEMES: [Theme; 34] = [
    Theme {
        key: "lava",
        group: "liquid",
        variants: &["sceneLava0", "sceneLava1", "sceneLava2", "sceneLava3"],
        music: Some(("musicLava", Overlay::PulseDots, 0.5)),
    },
    Theme {
        key: "velvet",
        group: "stage",
        variants: &[
            "sceneVelvet0",
            "sceneVelvet1",
            "sceneVelvet2",
            "sceneVelvet3",
        ],
        music: Some(("musicVelvet", Overlay::Equalizer, 0.85)),
    },
    Theme {
        key: "candles",
        group: "worship",
        variants: &[
            "sceneCandles0",
            "sceneCandles1",
            "sceneCandles2",
            "sceneCandles3",
        ],
        music: Some(("musicCandles", Overlay::Waveform, 0.28)),
    },
    Theme {
        key: "disco",
        group: "party",
        variants: &["sceneDisco0", "sceneDisco1", "sceneDisco2", "sceneDisco3"],
        music: Some(("musicDisco", Overlay::AudioRing, 0.38)),
    },
    Theme {
        key: "audioGroup",
        group: "audioGroup",
        variants: &["audioNeon", "audioOcean", "audioSilk", "audioGold"],
        music: None,
    },
    Theme {
        key: "mountains",
        group: "nature",
        variants: &[
            "sceneMountains0",
            "sceneMountains1",
            "sceneMountains2",
            "sceneMountains3",
        ],
        music: Some(("musicMountains", Overlay::Waveform, 0.86)),
    },
    Theme {
        key: "ocean",
        group: "nature",
        variants: &["sceneOcean0", "sceneOcean1", "sceneOcean2", "sceneOcean3"],
        music: Some(("musicOcean", Overlay::Equalizer, 0.5)),
    },
    Theme {
        key: "aurora",
        group: "nature",
        variants: &["aurora", "northernLights"],
        music: Some(("musicAurora", Overlay::Waveform, 0.5)),
    },
    Theme {
        key: "window",
        group: "stage",
        variants: &[
            "sceneWindow0",
            "sceneWindow1",
            "sceneWindow2",
            "sceneWindow3",
        ],
        music: Some(("musicWindow", Overlay::Equalizer, 0.9)),
    },
    Theme {
        key: "rays",
        group: "stage",
        variants: &["goldenRays", "copperBeams"],
        music: Some(("musicRays", Overlay::PulseDots, 0.5)),
    },
    Theme {
        key: "silk",
        group: "liquid",
        variants: &["sceneSilk0", "sceneSilk1", "sceneSilk2", "sceneSilk3"],
        music: Some(("musicSilk", Overlay::Waveform, 0.5)),
    },
    Theme {
        key: "flow",
        group: "liquid",
        variants: &[
            "silkDeepSea",
            "chromeRose",
            "crimsonPanels",
            "quietSilk",
            "violetMirror",
        ],
        music: Some(("musicFlow", Overlay::Waveform, 0.5)),
    },
    Theme {
        key: "chrome",
        group: "liquid",
        variants: &["liquidGold", "silverChrome"],
        music: Some(("musicChrome", Overlay::AudioRing, 0.5)),
    },
    Theme {
        key: "cathedral",
        group: "worship",
        variants: &[
            "sceneCathedral0",
            "sceneCathedral1",
            "sceneCathedral2",
            "sceneCathedral3",
        ],
        music: Some(("musicCathedral", Overlay::Waveform, 0.92)),
    },
    Theme {
        key: "easterSun",
        group: "worship",
        variants: &[
            "sceneSunrise0",
            "sceneSunrise1",
            "sceneSunrise2",
            "sceneSunrise3",
        ],
        music: Some(("musicEasterSun", Overlay::Waveform, 0.87)),
    },
    Theme {
        key: "cross",
        group: "worship",
        variants: &["lightCross", "emberCross"],
        music: Some(("musicCross", Overlay::Waveform, 0.86)),
    },
    Theme {
        key: "galaxy",
        group: "spaceGroup",
        variants: &[
            "sceneGalaxy0",
            "sceneGalaxy1",
            "sceneGalaxy2",
            "sceneGalaxy3",
        ],
        music: Some(("musicGalaxy", Overlay::AudioRing, 0.5)),
    },
    Theme {
        key: "danceFloor",
        group: "party",
        variants: &[
            "sceneDanceFloor0",
            "sceneDanceFloor1",
            "sceneDanceFloor2",
            "sceneDanceFloor3",
        ],
        music: Some(("musicDanceFloor", Overlay::Equalizer, 0.5)),
    },
    Theme {
        key: "fireworks",
        group: "party",
        variants: &[
            "sceneFireworks0",
            "sceneFireworks1",
            "sceneFireworks2",
            "sceneFireworks3",
        ],
        music: Some(("musicFireworks", Overlay::Equalizer, 0.9)),
    },
    Theme {
        key: "clouds",
        group: "nature",
        variants: &[
            "sceneClouds0",
            "sceneClouds1",
            "sceneClouds2",
            "sceneClouds3",
        ],
        music: Some(("musicClouds", Overlay::Waveform, 0.5)),
    },
    Theme {
        key: "christmasFx",
        group: "seasonal",
        variants: &[
            "christmasRuby",
            "christmasGold",
            "christmasFrost",
            "christmasPine",
        ],
        music: Some(("musicChristmasFx", Overlay::Waveform, 0.6)),
    },
    Theme {
        key: "bethlehem",
        group: "seasonal",
        variants: &[
            "sceneBethlehem0",
            "sceneBethlehem1",
            "sceneBethlehem2",
            "sceneBethlehem3",
        ],
        music: Some(("musicBethlehem", Overlay::Waveform, 0.86)),
    },
    Theme {
        key: "pines",
        group: "seasonal",
        variants: &["scenePines0", "scenePines1", "scenePines2", "scenePines3"],
        music: Some(("musicPines", Overlay::Equalizer, 0.9)),
    },
    Theme {
        key: "snowVillage",
        group: "seasonal",
        variants: &[
            "sceneSnowVillage0",
            "sceneSnowVillage1",
            "sceneSnowVillage2",
            "sceneSnowVillage3",
        ],
        music: Some(("musicSnowVillage", Overlay::Waveform, 0.24)),
    },
    Theme {
        key: "wave",
        group: "abstractGroup",
        variants: &["wave", "lineTide"],
        music: Some(("musicWave", Overlay::Waveform, 0.5)),
    },
    Theme {
        key: "ripple",
        group: "abstractGroup",
        variants: &["ripple"],
        music: Some(("musicRipple", Overlay::AudioRing, 0.5)),
    },
    Theme {
        key: "grid",
        group: "abstractGroup",
        variants: &["grid"],
        music: Some(("musicGrid", Overlay::Equalizer, 0.5)),
    },
    Theme {
        key: "mesh",
        group: "abstractGroup",
        variants: &["glowField", "lilacFlutes", "oliveMosaic", "oxbloodPanels"],
        music: Some(("musicMesh", Overlay::AudioRing, 0.5)),
    },
    Theme {
        key: "bokeh",
        group: "abstractGroup",
        variants: &["warmBokeh", "saffronPools"],
        music: Some(("musicBokeh", Overlay::PulseDots, 0.5)),
    },
    Theme {
        key: "smoke",
        group: "abstractGroup",
        variants: &["morningHaze", "emberHalftone"],
        music: Some(("musicSmoke", Overlay::Waveform, 0.5)),
    },
    Theme {
        key: "orb",
        group: "abstractGroup",
        variants: &["sunriseOrb", "jadeSphere"],
        music: Some(("musicOrb", Overlay::AudioRing, 0.5)),
    },
    Theme {
        key: "bands",
        group: "abstractGroup",
        variants: &["cobaltBands", "cobaltHalo"],
        music: Some(("musicBands", Overlay::Equalizer, 0.5)),
    },
    Theme {
        key: "vortex",
        group: "abstractGroup",
        variants: &["plumVortex", "plumSwirl"],
        music: Some(("musicVortex", Overlay::AudioRing, 0.5)),
    },
    Theme {
        key: "horizon",
        group: "abstractGroup",
        variants: &["emberHorizon", "blueHorizon"],
        music: Some(("musicHorizon", Overlay::Equalizer, 0.4)),
    },
];

/// The theme that offers `key`.
pub fn theme(key: &str) -> Option<&'static Theme> {
    THEMES.iter().find(|theme| theme.keys().any(|k| k == key))
}

pub(crate) fn preset_keys() -> impl Iterator<Item = &'static str> {
    ["wave", "aurora", "ripple", "grid"]
        .into_iter()
        .chain(GALLERY.iter().map(|preset| preset.key))
        .chain(THEMES.iter().flat_map(Theme::keys))
}

pub fn preset_design(key: &str) -> Option<Design> {
    if let Some((theme, kind, height)) = THEMES.iter().find_map(|theme| {
        let (music, kind, height) = theme.music?;
        (music == key).then_some((theme, kind, height))
    }) {
        let mut design = preset_design(theme.variants[0])?;
        let mut layer = Layer::new(kind, design.light_color.clone());
        layer.opacity = 0.9;
        layer.y = height;
        layer.size = if matches!(kind, Overlay::AudioRing | Overlay::PulseDots) {
            0.62
        } else {
            0.95
        };
        design.studio.layers.push(layer);
        design.studio.sensitivity = 0.8;
        return Some(design);
    }
    match key {
        "wave" => Some(Design::preset(Look::Wave)),
        "aurora" => Some(Design::preset(Look::Aurora)),
        "ripple" => Some(Design::preset(Look::Ripple)),
        "grid" => Some(Design::preset(Look::Grid)),
        _ => GALLERY
            .iter()
            .find(|preset| preset.key == key)
            .map(Preset::design)
            .or_else(|| scene_preset(key)),
    }
}

fn scene_preset(key: &str) -> Option<Design> {
    for (look, variants) in COLLECTIONS {
        for (i, (name, palette, kind)) in variants.into_iter().enumerate() {
            if name != key {
                continue;
            }
            let mut design = Design::preset(look);
            apply_palette(&mut design, PALETTES[palette].1);
            let mut style = design.style();
            style.detail = 3.0;
            // One turn of a mirror ball per loop; anything faster reads as flicker on the walls.
            style.loop_seconds = if look == Look::Disco {
                30.
            } else {
                [16., 24., 20., 18.][i]
            };
            style.variation = [0., 3.8, 11., 7.4][i];
            style.movement = [0.6, 0.35, 0.9, 1.][i];
            style.effects.shape = [0.55, 0.32, 0.74, 0.92][i];
            style.effects.texture = if look == Look::Velvet {
                [0., 0., 0.32, 0.][i]
            } else {
                [0.58, 0.85, 0.32, 0.74][i]
            };
            style.glow = [0.14, 0.24, 0.08, 0.18][i];
            style.vignette = 0.46;
            style.grain = 0.06;
            design.intensity = 1.;
            design.style = Some(style);
            let mut layer = Layer::new(kind, design.light_color.clone());
            layer.opacity = match kind {
                Overlay::Mist | Overlay::Beams => 0.16,
                Overlay::Snow => 0.6,
                _ => 0.3,
            };
            if look == Look::Mesh {
                design.studio.sensitivity = 0.8;
                layer.opacity = 1.;
                layer.size = [0.62, 0.95, 0.95, 0.62][i];
                style.brightness = 0.82;
                design.intensity = 0.45;
                design.style = Some(style);
            }
            if look == Look::Bokeh {
                layer.opacity = 1.;
                layer.color = ["#c81236", "#ffb65b", "#baddff", "#ffdb83"][i].into();
                layer.size = [0.62, 0.5, 0.45, 0.35][i];
                style.warp = 0.3;
                design.style = Some(style);
                design.intensity = 0.6;
                if i == 3 {
                    let mut snow = Layer::new(Overlay::Snow, design.light_color.clone());
                    snow.opacity = 0.4;
                    design.studio.layers.push(snow);
                }
            }
            // Fabric and liquid carry their own scene, so the overlay stays out.
            if look == Look::Velvet {
                design.studio.light = Some([0.5, 0.05]);
            } else if !matches!(look, Look::Lava | Look::Silk) {
                design.studio.layers.push(layer);
            }
            return Some(design);
        }
    }
    None
}

pub const FINISHES: [(Finish, &str); 32] = [
    (Finish::Reeded, "reeded"),
    (Finish::Frosted, "frosted"),
    (Finish::Mirror, "mirror"),
    (Finish::Kaleido, "filterKaleido"),
    (Finish::Mosaic, "mosaic"),
    (Finish::ShiftedTiles, "filterShiftedTiles"),
    (Finish::Panels, "panels"),
    (Finish::Ripple, "rippleFinish"),
    (Finish::Slices, "filterSlices"),
    (Finish::Prism, "prism"),
    (Finish::Halftone, "halftone"),
    (Finish::Lines, "filterLines"),
    (Finish::Strips, "filterStrips"),
    (Finish::Seams, "filterSeams"),
    (Finish::Blinds, "blinds"),
    (Finish::ArchMask, "filterArchMask"),
    (Finish::Fade, "filterFade"),
    (Finish::Vignette, "filterVignette"),
    (Finish::Posterize, "filterPosterize"),
    (Finish::Shine, "filterShine"),
    (Finish::Spotlight, "filterSpotlight"),
    (Finish::Bloom, "bloom"),
    (Finish::Trails, "filterTrails"),
    (Finish::RainGlass, "filterRainGlass"),
    (Finish::HeatShimmer, "filterHeatShimmer"),
    (Finish::ColorSplit, "filterColorSplit"),
    (Finish::BorderGlow, "filterBorderGlow"),
    (Finish::OldFilm, "filterOldFilm"),
    (Finish::ScanLines, "filterScanLines"),
    (Finish::LedWall, "filterLedWall"),
    (Finish::TwoColor, "filterTwoColor"),
    (Finish::LightLeaks, "filterLightLeaks"),
];

/// Shadow, midtone, glow and highlight.
pub const PALETTES: [(&str, [&str; 4]); 27] = [
    ("deepSea", ["#020611", "#0b6e8f", "#38c6c0", "#d8fff3"]),
    ("ember", ["#080201", "#a3260b", "#f2701d", "#ffd59a"]),
    ("lavender", ["#07040f", "#6b4bb8", "#c79bf2", "#fbe9ff"]),
    ("northern", ["#01060a", "#11a36f", "#5ef0c0", "#c9b6ff"]),
    ("goldHour", ["#070401", "#9b6a14", "#e8b649", "#fff4d1"]),
    ("rose", ["#0a0207", "#b8336a", "#f28fb4", "#ffe3ee"]),
    ("midnight", ["#02030a", "#24348f", "#5a7bea", "#cfe0ff"]),
    ("mono", ["#000000", "#555555", "#aaaaaa", "#f2f2f2"]),
    ("sunrise", ["#0b0310", "#d1406a", "#f7a35c", "#fff1c1"]),
    ("glacier", ["#03080d", "#4f8fb3", "#a9d8ea", "#ffffff"]),
    ("olive", ["#050602", "#5c6b1f", "#b2bf5a", "#f1f4d0"]),
    ("crimson", ["#050001", "#6e0015", "#d1213d", "#ff9aa6"]),
    ("copper", ["#050201", "#7a3814", "#c9773b", "#f6c79a"]),
    ("cobalt", ["#01020a", "#0f2fa8", "#3d6ff2", "#c4d6ff"]),
    ("oxblood", ["#040001", "#4d0a10", "#9b1c24", "#e8857a"]),
    ("saffron", ["#060300", "#8a4d07", "#e3992a", "#ffe2a3"]),
    ("jade", ["#010504", "#0c5c45", "#2fae86", "#b9f0d8"]),
    ("plum", ["#050107", "#55165f", "#a347a8", "#f0c2ec"]),
    ("steel", ["#020304", "#3a4652", "#8e9aa6", "#eef2f5"]),
    ("violetNight", ["#02010a", "#3a1d8f", "#7d5cf0", "#ddd2ff"]),
    ("dusk", ["#060a1c", "#7c3c70", "#f0875c", "#ffe4b5"]),
    ("alpenglow", ["#080e1c", "#64779f", "#eda58c", "#fff1de"]),
    ("harbor", ["#020d13", "#2a7480", "#eb9c48", "#ffe9c4"]),
    ("neonNight", ["#05030f", "#7727a0", "#ff5a9e", "#ffdff0"]),
    ("iris", ["#03040f", "#4a3dbd", "#b86cee", "#ffe6fb"]),
    ("mistyForest", ["#040b0c", "#3e6966", "#b7cdb2", "#fff3d8"]),
    ("royalGold", ["#040612", "#2e4a94", "#e2aa42", "#fff2cf"]),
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
            Look::Aurora => [1.0, 4.0, 0.6, 0.5, 1.1, 0.5, 0.5, 0.45],
            Look::Flow => [1.6, 3.0, 0.6, 0.4, 1.0, 0.6, 0.4, 0.2],
            Look::Mesh => [1.0, 3.0, 0.5, 0.6, 1.0, 0.5, 0.3, 0.2],
            Look::Rays => [1.0, 4.0, 0.6, 0.5, 1.0, 0.4, 0.4, 0.6],
            Look::Lines => [1.0, 3.0, 0.6, 0.5, 0.8, 0.3, 0.5, 0.45],
            Look::Bokeh => [1.0, 3.0, 0.55, 0.4, 0.9, 0.5, 0.35, 0.4],
            Look::Smoke => [1.0, 5.0, 0.6, 0.45, 0.9, 0.4, 0.4, 0.5],
            Look::Orb => [1.0, 4.0, 0.5, 0.5, 1.0, 0.4, 0.55, 0.5],
            Look::Cross => [1.0, 3.0, 0.3, 0.5, 1.0, 0.4, 0.5, 0.5],
            Look::Bands => [1.0, 3.0, 0.3, 0.5, 1.0, 0.45, 0.55, 0.4],
            Look::Vortex => [1.0, 3.0, 0.4, 0.5, 1.0, 0.5, 0.3, 0.4],
            Look::Sphere => [1.0, 3.0, 0.3, 0.5, 1.0, 0.3, 0.5, 0.35],
            Look::Pools => [1.0, 4.0, 0.5, 0.45, 1.0, 0.25, 0.4, 0.4],
            Look::Beams => [1.0, 3.0, 0.5, 0.5, 1.0, 0.5, 0.68, 0.35],
            Look::Chrome => [1.9, 2.0, 0.6, 0.1, 1.0, 0.4, 0.75, 0.3],
            Look::Horizon => [1.0, 3.0, 0.4, 0.3, 1.0, 0.4, 0.25, 0.4],
            _ => [1.0, 1.0, 0.45, 1.0, 0.85, 0.25, 0.5, 0.5],
        })
    }
}

struct Preset {
    key: &'static str,
    look: Look,
    colors: [&'static str; 4],
    customize: fn(&mut Design, &mut Style),
}

impl Preset {
    fn design(&self) -> Design {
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

/// The shaders and saved designs use five stops; the second follows from the shadow and midtone.
pub fn color_stops([shadow, mid, glow, highlight]: [&str; 4]) -> [String; 5] {
    let low = match (super::color_channels(shadow), super::color_channels(mid)) {
        (Ok(shadow), Ok(mid)) => {
            let [blue, green, red]: [u16; 3] =
                std::array::from_fn(|c| (u16::from(shadow[c]) * 7 + u16::from(mid[c]) * 3) / 10);
            format!("#{red:02x}{green:02x}{blue:02x}")
        }
        // Validation of the design reports the invalid color itself.
        _ => shadow.into(),
    };
    [
        shadow.into(),
        low,
        mid.into(),
        glow.into(),
        highlight.into(),
    ]
}

pub fn apply_palette(design: &mut Design, palette: [&str; 4]) {
    let [shadow, low, mid, glow, highlight] = color_stops(palette);
    design.dark_color = shadow;
    design.mid_colors = Some([low, mid, glow]);
    design.light_color = highlight;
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
    let looks: Vec<Look> = LOOKS
        .iter()
        .map(|(look, ..)| *look)
        .filter(|look| !look.is_words() && !look.hears_sound())
        .collect();
    let look = looks[usize::from(seed[0]) % looks.len()];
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
            // Half of the designs stay without a filter.
            finish: FINISHES
                .get(usize::from(seed[2]) % (FINISHES.len() * 2))
                .map_or(Finish::None, |(finish, _)| *finish),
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
    colors: [&'static str; 4],
    customize: fn(&mut Design, &mut Style),
) -> Preset {
    Preset {
        key,
        look,
        colors,
        customize,
    }
}

const GALLERY: [Preset; 29] = [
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
    preset("goldenRays", Look::Rays, PALETTES[4].1, |_, _| {}),
    preset("lineTide", Look::Lines, PALETTES[6].1, |_, style| {
        style.warp = 0.8;
        style.effects.shape = 0.7;
    }),
    preset("warmBokeh", Look::Bokeh, PALETTES[15].1, |design, style| {
        design.intensity = 1.3;
        style.warp = 0.8;
        style.effects.shape = 0.55;
    }),
    preset("morningHaze", Look::Smoke, PALETTES[9].1, |_, style| {
        style.effects.texture = 0.8;
    }),
    preset("sunriseOrb", Look::Orb, PALETTES[8].1, |_, _| {}),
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
        style.scale = 1.3;
        style.warp = 0.4;
        style.brightness = 1.6;
        design.intensity = 0.85;
        style.softness = 0.8;
        style.effects.shape = 0.9;
        style.effects.space = 0.3;
    }),
    preset("oxbloodPanels", Look::Mesh, PALETTES[14].1, |_, style| {
        style.effects.finish = Finish::Panels;
        style.effects.finish_amount = 0.7;
        style.effects.finish_size = 0.4;
        style.effects.space = 0.5;
    }),
    preset("violetMirror", Look::Flow, PALETTES[24].1, |_, style| {
        style.effects.finish = Finish::Mirror;
        style.effects.finish_amount = 1.0;
        style.effects.finish_size = 0.2;
        style.effects.space = 0.5;
    }),
    preset(
        "glowField",
        Look::Mesh,
        ["#010403", "#0b5c47", "#3fe0b0", "#d9c8ff"],
        |design, style| {
            style.warp = 0.4;
            style.movement = 0.35;
            design.intensity = 0.8;
            style.effects.shape = 0.25;
            style.effects.texture = 0.35;
            style.grain = 0.08;
            style.vignette = 0.6;
            style.effects.space = 0.3;
            style.effects.space_size = 0.45;
            style.effects.soften = 0.5;
            style.glow = 0.45;
            style.effects.glow_size = 0.6;
        },
    ),
    preset(
        "emberCross",
        Look::Cross,
        ["#040001", "#6e0c12", "#d23a2c", "#fff0e8"],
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
        ["#010100", "#3a2508", "#b07d22", "#fff0c8"],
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

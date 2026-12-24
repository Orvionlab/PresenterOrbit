//! ProPresenter's media effect library (`GLSL/*.rvfx`) for native output.
//!
//! Effects are identified by their ProPresenter UUID and keep the variables of
//! the library descriptors. Each effect is an Orbit reimplementation, in `effects.wgsl`
//! for the graphics card and here for the CPU; ProPresenter's shaders are not used. A media asset carries an ordered chain
//! of effects (`mediaEffects`) that is applied after its color adjustments.

use crate::worker_pool;
use image::RgbaImage;

use serde_json::{json, Value};
use std::f32::consts::{PI, TAU};

pub(crate) mod gpu;

/// `effects.wgsl` numbers its cases in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectKind {
    AlphaAdjust,
    AdjustColor,
    RgbAdjust,
    Blur,
    CrtMonitor,
    ColorBlobs,
    ColorFilter,
    ColorInvert,
    ColorKey,
    ColorPosterize,
    ColorSwap,
    Dots,
    EdgeBlur,
    EdgeOutline,
    Emboss,
    GrayInvert,
    Halftone,
    HeatSignature,
    Hexagon,
    ImageDistortion,
    Kaleidoscope1,
    Kaleidoscope2,
    LensDistortion,
    OldFilm,
    Picasso,
    Pixelize,
    Plasma,
    RadialBlur,
    RippleCenter,
    RippleSide,
    Sepia,
    Shake,
    Stars,
    Strobe,
    Tile,
    Toon,
    TwoColor,
    Vignette,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VariableKind {
    Number {
        min: f64,
        max: f64,
    },
    Integer {
        min: f64,
        max: f64,
    },
    /// An opaque RGB color, stored in Orbit as `#rrggbb`.
    Color,
}

/// One adjustable effect setting; `value` is the library value (RGB for colors).
pub struct Variable {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: VariableKind,
    pub value: [f64; 3],
}

const fn number(
    name: &'static str,
    label: &'static str,
    min: f64,
    max: f64,
    value: f64,
) -> Variable {
    Variable {
        name,
        label,
        kind: VariableKind::Number { min, max },
        value: [value, 0.0, 0.0],
    }
}

const fn integer(
    name: &'static str,
    label: &'static str,
    min: f64,
    max: f64,
    value: f64,
) -> Variable {
    Variable {
        name,
        label,
        kind: VariableKind::Integer { min, max },
        value: [value, 0.0, 0.0],
    }
}

const fn color(name: &'static str, label: &'static str, value: [f64; 3]) -> Variable {
    Variable {
        name,
        label,
        kind: VariableKind::Color,
        value,
    }
}

pub struct Entry {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: EffectKind,
    pub variables: &'static [Variable],
}

const WHITE: [f64; 3] = [1.0, 1.0, 1.0];

/// ProPresenter's media effect library, keyed by its render UUIDs. Background
/// Blur and Background Invert are object fill effects (EDT-17), not media effects.
#[rustfmt::skip]
pub const CATALOG: &[Entry] = &[
    Entry { id: "56C8A640-8BFF-4AFF-BBA5-23134683DB2F", name: "Alpha Adjust", kind: EffectKind::AlphaAdjust, variables: &[number("amount", "Amount", 0.0, 1.0, 1.0)] },
    Entry { id: "D4C199A9-64D7-4CCB-8C26-443E7A9C5C03", name: "Adjust Color", kind: EffectKind::AdjustColor, variables: &[
        number("hue", "Hue", -std::f64::consts::PI, std::f64::consts::PI, 0.0),
        number("saturation", "Saturation", 0.0, 2.0, 1.0),
        number("brightness", "Brightness", -1.0, 1.0, 0.0),
        number("contrast", "Contrast", 0.0, 2.0, 1.0),
    ] },
    Entry { id: "453B8725-AAB6-427A-8FCE-570B8AB52790", name: "RGB Adjust", kind: EffectKind::RgbAdjust, variables: &[
        number("red", "Red", 0.0, 1.0, 1.0), number("green", "Green", 0.0, 1.0, 1.0), number("blue", "Blue", 0.0, 1.0, 1.0),
    ] },
    Entry { id: "D84CE4A3-D1C3-4F7C-AA75-4C645A3621F2", name: "Blur", kind: EffectKind::Blur, variables: &[number("blurAmount", "Intensity", 0.0, 1.0, 0.5)] },
    Entry { id: "0AD74569-93D8-4849-8E07-A05CCFB15620", name: "CRT Monitor", kind: EffectKind::CrtMonitor, variables: &[
        number("strength", "Strength", 0.5, 1.7, 1.2), number("uPixelSize", "Size", 1.5, 5.0, 3.0),
    ] },
    Entry { id: "0630A39C-69E9-4403-B428-3138939673A3", name: "Color Blobs", kind: EffectKind::ColorBlobs, variables: &[
        number("blendValue", "Blend Amount", 0.01, 1.0, 0.5), number("speed", "Speed", 0.01, 1.0, 0.5),
    ] },
    Entry { id: "85A535EF-4EFC-4105-B8C7-C65C53376B87", name: "Color Filter", kind: EffectKind::ColorFilter, variables: &[color("pickedColor", "Blend Color", [1.0, 0.0, 0.0])] },
    Entry { id: "EDF55F11-1A1E-4BF3-9718-FA2D3731626D", name: "Color Invert", kind: EffectKind::ColorInvert, variables: &[] },
    Entry { id: "469387A2-681A-458E-9414-DAB953C1564F", name: "Color Key", kind: EffectKind::ColorKey, variables: &[
        color("srcColor", "Color", WHITE), number("tolerance", "Tolerance", 0.01, 1.0, 0.5),
    ] },
    Entry { id: "F888F8FF-605A-4B2E-A20D-6FFA7C3E6E00", name: "Color Posterize", kind: EffectKind::ColorPosterize, variables: &[
        number("numOfColors", "Color Count", 1.0, 14.0, 7.0), number("gammaValue", "Gamma", 0.1, 1.1, 0.5),
    ] },
    Entry { id: "7511AE15-3C2D-4840-BD66-DDC0C4A3DABE", name: "Color Swap", kind: EffectKind::ColorSwap, variables: &[
        number("tolerance", "Tolerance", 0.01, 1.0, 0.5), color("srcColor", "Old Color", WHITE), color("dstColor", "New Color", WHITE),
    ] },
    Entry { id: "A6FD4AC9-6C4C-47C5-9FC0-AAD551C4642E", name: "Dots", kind: EffectKind::Dots, variables: &[
        number("outlineAmount", "Intensity", 0.0, 1.0, 0.5), number("colorLevel", "Color", 0.0, 1.0, 0.5),
    ] },
    Entry { id: "AF83B133-D6A1-487C-BD9E-8579FA49B4E0", name: "Edge Blur", kind: EffectKind::EdgeBlur, variables: &[
        number("blurAmount", "Amount", 0.0, 1.0, 0.5), number("blurRadius", "Radius", 0.0, 1.0, 0.25),
    ] },
    Entry { id: "86BA6E3E-358F-4DA2-93C4-6A2C0EC831DA", name: "Edge Outline", kind: EffectKind::EdgeOutline, variables: &[
        number("outlineAmount", "Intensity", 0.0, 1.0, 0.5), number("colorLevel", "Color", 0.0, 1.0, 0.5),
    ] },
    Entry { id: "D2C1718A-571B-4844-BD72-7C13193E8F26", name: "Emboss", kind: EffectKind::Emboss, variables: &[
        number("lightX", "Light X", 0.0, 1.0, 0.0), number("lightY", "Light Y", 0.0, 1.0, 1.0),
    ] },
    Entry { id: "4FDA3849-C39D-4269-AADA-B963944900B7", name: "Gray Invert", kind: EffectKind::GrayInvert, variables: &[] },
    Entry { id: "ADF80D5E-FD27-47BD-AFA6-8D4167364567", name: "Halftone", kind: EffectKind::Halftone, variables: &[
        number("sharpnessValue", "Sharpness", 0.0, 1.0, 0.5), number("gcrValue", "Gray Components", 0.0, 2.0, 1.0), number("ucrValue", "Color Removal", 0.0, 1.0, 0.5),
    ] },
    Entry { id: "F3F254AF-BF83-412D-B802-51E42A25FDF9", name: "Heat Signature", kind: EffectKind::HeatSignature, variables: &[] },
    Entry { id: "690831F6-A8A4-4B70-9AEB-E9A5E7FBDF63", name: "Hexagon", kind: EffectKind::Hexagon, variables: &[number("hexSize", "Size", 10.0, 100.0, 50.0)] },
    Entry { id: "8A0F0EB7-1F75-484B-8367-C390D94EA6C0", name: "Image Distortion", kind: EffectKind::ImageDistortion, variables: &[number("scale", "Scale", 1.0, 2.0, 1.5)] },
    Entry { id: "17A42D1F-BC36-48D6-B9F6-110CB3AA93F9", name: "Kaleidoscope 1", kind: EffectKind::Kaleidoscope1, variables: &[
        number("speed", "Speed", 0.0, 1.0, 0.5), integer("numSides", "Sides", 2.0, 20.0, 7.0),
        number("centerX", "Center X", -1.0, 1.0, 0.0), number("centerY", "Center Y", -1.0, 1.0, 0.0),
    ] },
    Entry { id: "47BAC53A-761B-478D-AC74-2CA7A8CFB7D5", name: "Kaleidoscope 2", kind: EffectKind::Kaleidoscope2, variables: &[
        number("speed", "Speed", 0.0, 1.0, 0.5), integer("numSides", "Sides", 4.0, 20.0, 7.0),
        number("centerX", "Center X", -1.0, 1.0, 0.0), number("centerY", "Center Y", -1.0, 1.0, 0.0),
    ] },
    Entry { id: "291C7C20-07C5-42D2-92C9-45C173D69898", name: "Lens Distortion", kind: EffectKind::LensDistortion, variables: &[
        number("lensSize", "Lens Size", 0.0, 2.0, 1.0), number("colorDistort", "Color Distortion", 0.0, 2.0, 1.0),
    ] },
    Entry { id: "18CB8C8C-F23D-44B0-98BE-ECEB22B29D35", name: "Old Film", kind: EffectKind::OldFilm, variables: &[
        number("sepiaValue", "Sepia Effect", 0.0, 1.0, 0.5), number("noiseValue", "Noise Level", 0.0, 1.0, 0.5),
        number("scratchValue", "Scratches", 0.0, 1.0, 0.5), number("radius", "Vignette", 0.0, 1.0, 0.5),
        number("frequency", "Frequency", 0.0, 1.0, 0.5), number("intensity", "Intensity", 0.0, 0.2, 0.02),
    ] },
    Entry { id: "9A5ED7A4-8339-43C2-BABB-180AC20D4C07", name: "Picasso", kind: EffectKind::Picasso, variables: &[number("speed", "Animate", 0.0, 1.0, 0.0)] },
    Entry { id: "54E8E7F0-2302-4CBE-A63D-02D56915A79A", name: "Pixelize", kind: EffectKind::Pixelize, variables: &[number("pixelSize", "Size", 0.01, 1.0, 0.5)] },
    Entry { id: "E19D17CE-03B7-4C58-BD56-FF79C6875651", name: "Plasma", kind: EffectKind::Plasma, variables: &[
        number("blendValue", "Blend", 0.01, 1.0, 0.5), number("speed", "Speed", 0.01, 1.0, 0.5),
    ] },
    Entry { id: "6BC757C8-3F76-4E7E-885A-7A7C944465A5", name: "Radial Blur", kind: EffectKind::RadialBlur, variables: &[
        number("blendValue", "Blend", 0.01, 1.0, 0.5), number("speed", "Speed", 0.01, 1.0, 0.5),
        number("iterations", "Iterations", 4.0, 24.0, 10.0), number("decay", "Decay", 0.8, 1.05, 0.97),
    ] },
    Entry { id: "D0C7FA30-C4D6-4F6D-86D9-CA27099D56EC", name: "Ripple Center", kind: EffectKind::RippleCenter, variables: &[number("speed", "Speed", 0.0, 2.0, 1.0)] },
    Entry { id: "2A34B3FB-0AC5-4C7D-B07E-05FE83D796B4", name: "Ripple Side", kind: EffectKind::RippleSide, variables: &[number("speed", "Speed", 0.0, 2.0, 1.0)] },
    Entry { id: "06157C8E-D971-4F06-9ECA-2663664E22A6", name: "Sepia", kind: EffectKind::Sepia, variables: &[] },
    Entry { id: "5472C6A3-59A0-4ED5-AE13-0059E2D185C9", name: "Shake", kind: EffectKind::Shake, variables: &[
        number("frequency", "Frequency", 0.0, 1.0, 0.5), number("intensity", "Intensity", 0.0, 1.0, 0.5),
    ] },
    Entry { id: "55BB6AA1-9133-4CE4-991B-7BF5149E6834", name: "Stars", kind: EffectKind::Stars, variables: &[
        number("speed", "Speed", 0.0, 20.0, 10.0), number("blendValue", "Blend", 0.0, 1.0, 0.5),
    ] },
    Entry { id: "DA373B28-6AD6-499D-8AD4-11E2ADC73475", name: "Strobe", kind: EffectKind::Strobe, variables: &[
        number("frequency", "Frequency", 0.0, 1.0, 0.5), number("strobeLength", "Length", 0.0, 1.0, 0.05),
        number("strobeBlend", "Blend", 0.0, 1.0, 1.0), number("randomness", "Randomness", 0.0, 1.0, 0.5),
        color("strobeColor", "Color", WHITE),
    ] },
    Entry { id: "4FF40112-9D47-43BA-A381-B685D13F5A89", name: "Tile", kind: EffectKind::Tile, variables: &[
        number("cells", "Cells", 1.0, 32.0, 1.0), integer("gridSize", "Size", 0.0, 20.0, 1.0),
    ] },
    Entry { id: "3A7A9FFF-F027-4EFD-94CC-429A491485C7", name: "Toon", kind: EffectKind::Toon, variables: &[
        integer("colorLevels", "Number of colors", 1.0, 16.0, 8.0), number("saturation", "Saturation", 0.0, 1.0, 0.5),
    ] },
    Entry { id: "258D3830-8496-4712-AAAE-A68BCA23D805", name: "Two Color", kind: EffectKind::TwoColor, variables: &[
        color("darkColor", "Dark Color", WHITE), color("brightColor", "Bright Color", WHITE),
    ] },
    Entry { id: "42E83016-41DC-43AB-8061-9A93256DDA46", name: "Vignette", kind: EffectKind::Vignette, variables: &[number("radius", "Radius", 0.0, 100.0, 50.0)] },
];

/// The longest chain a media asset may carry.
pub const MAX_CHAIN: usize = 16;

pub fn catalog_entry(id: &str) -> Option<&'static Entry> {
    CATALOG
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(id))
}

fn color_hex(rgb: [f64; 3]) -> String {
    crate::native_transitions::color_hex(rgb)
}

/// Finds an effect variable by name or label. ProPresenter files name variables
/// by their label ("Hue"), while descriptors use camel-case names ("hue").
pub fn find_variable(entry: &Entry, name: &str) -> Option<&'static Variable> {
    let entry = catalog_entry(entry.id)?;
    entry.variables.iter().find(|variable| {
        variable.name.eq_ignore_ascii_case(name) || variable.label.eq_ignore_ascii_case(name)
    })
}

/// Reads a variable value from its Orbit form, if valid.
pub fn variable_value(variable: &Variable, value: &Value) -> Option<[f64; 3]> {
    match variable.kind {
        VariableKind::Number { min, max } => value
            .as_f64()
            .filter(|number| number.is_finite() && (min..=max).contains(number))
            .map(|number| [number, 0.0, 0.0]),
        VariableKind::Integer { min, max } => value
            .as_f64()
            .filter(|number| number.fract() == 0.0 && (min..=max).contains(number))
            .map(|number| [number, 0.0, 0.0]),
        VariableKind::Color => value
            .as_str()
            .and_then(crate::native_transitions::parse_color_hex),
    }
}

/// The Orbit form of a variable value.
pub fn variable_json(variable: &Variable, value: [f64; 3]) -> Value {
    match variable.kind {
        VariableKind::Color => json!(color_hex(value)),
        _ => json!(value[0]),
    }
}

/// The catalogue as the renderer lists it.
pub fn catalog_value() -> Value {
    Value::Array(
        CATALOG
            .iter()
            .map(|entry| {
                json!({
                    "id": entry.id,
                    "name": entry.name,
                    "variables": entry.variables.iter().map(|variable| {
                        let mut value = json!({
                            "name": variable.name,
                            "label": variable.label,
                            "value": variable_json(variable, variable.value),
                        });
                        match variable.kind {
                            VariableKind::Number { min, max } | VariableKind::Integer { min, max } => {
                                value["type"] = json!(if matches!(variable.kind, VariableKind::Integer { .. }) { "integer" } else { "number" });
                                value["min"] = json!(min);
                                value["max"] = json!(max);
                            }
                            VariableKind::Color => value["type"] = json!("color"),
                        }
                        value
                    }).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

/// Validates a media effect chain: `[{effectId, enabled, variables?}]`.
pub fn validate_chain(value: &Value) -> Result<(), String> {
    let chain = value.as_array().ok_or("mediaEffects must be an array.")?;
    if chain.len() > MAX_CHAIN {
        return Err(format!(
            "A media effect chain holds at most {MAX_CHAIN} effects."
        ));
    }
    for effect in chain {
        let object = effect
            .as_object()
            .ok_or("A media effect must be an object.")?;
        if let Some(key) = object
            .keys()
            .find(|key| !matches!(key.as_str(), "effectId" | "enabled" | "variables"))
        {
            return Err(format!("Unsupported media effect field: {key}."));
        }
        let id = object
            .get("effectId")
            .and_then(Value::as_str)
            .ok_or("A media effect requires an effectId.")?;
        let entry = catalog_entry(id).ok_or_else(|| format!("Unknown media effect: {id}."))?;
        if !object.get("enabled").is_some_and(Value::is_boolean) {
            return Err(format!("{} requires a boolean enabled flag.", entry.name));
        }
        if let Some(variables) = object.get("variables") {
            let variables = variables
                .as_object()
                .ok_or("Media effect variables must be an object.")?;
            for (name, value) in variables {
                let variable = entry
                    .variables
                    .iter()
                    .find(|variable| variable.name == name)
                    .ok_or_else(|| format!("{} has no {name} variable.", entry.name))?;
                if variable_value(variable, value).is_none() {
                    return Err(match variable.kind {
                        VariableKind::Number { min, max } => {
                            format!(
                                "{} {} must be between {min} and {max}.",
                                entry.name, variable.label
                            )
                        }
                        VariableKind::Integer { min, max } => format!(
                            "{} {} must be a whole number between {min} and {max}.",
                            entry.name, variable.label
                        ),
                        VariableKind::Color => {
                            format!("{} {} must be a #rrggbb color.", entry.name, variable.label)
                        }
                    });
                }
            }
        }
    }
    Ok(())
}

/// An enabled effect with every variable resolved, in catalogue order.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedEffect {
    pub kind: EffectKind,
    pub values: Vec<[f64; 3]>,
}

impl ResolvedEffect {
    fn number(&self, index: usize) -> f32 {
        self.values[index][0] as f32
    }

    fn color(&self, index: usize) -> [f32; 3] {
        self.values[index].map(|value| value as f32)
    }

    /// Whether the effect changes over time and so needs a new frame each tick.
    pub fn animates(&self) -> bool {
        match self.kind {
            EffectKind::ColorBlobs
            | EffectKind::OldFilm
            | EffectKind::Plasma
            | EffectKind::RadialBlur
            | EffectKind::Shake
            | EffectKind::Stars
            | EffectKind::Strobe => true,
            EffectKind::RippleCenter
            | EffectKind::RippleSide
            | EffectKind::Picasso
            | EffectKind::Kaleidoscope1
            | EffectKind::Kaleidoscope2 => self.number(0) > 0.0,
            _ => false,
        }
    }
}

/// Resolves a validated chain, skipping disabled effects and neutral color adjustments.
pub fn resolve_chain(value: &Value) -> Result<Vec<ResolvedEffect>, String> {
    validate_chain(value)?;
    Ok(value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|effect| effect["enabled"] == true)
        .filter_map(|effect| {
            let entry = catalog_entry(effect["effectId"].as_str()?)?;
            let values: Vec<_> = entry
                .variables
                .iter()
                .map(|variable| {
                    effect
                        .get("variables")
                        .and_then(|variables| variables.get(variable.name))
                        .and_then(|value| variable_value(variable, value))
                        .unwrap_or(variable.value)
                })
                .collect();
            if entry.kind == EffectKind::AdjustColor
                && values
                    == [
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                    ]
            {
                return None;
            }
            Some(ResolvedEffect {
                kind: entry.kind,
                values,
            })
        })
        .collect())
}

/// How a buffer stores its pixels; effects compute with straight-alpha RGBA in `0..=1`.
/// Effects read and write the picture's bytes directly, so only a chain needs float buffers.
pub(crate) trait Pixel: Copy + Send + Sync {
    const ZERO: Self;
    fn load(self) -> [f32; 4];
    fn store(color: [f32; 4]) -> Self;
}

impl Pixel for [f32; 4] {
    const ZERO: Self = [0.0; 4];

    #[inline(always)]
    fn load(self) -> [f32; 4] {
        self
    }

    #[inline(always)]
    fn store(color: [f32; 4]) -> Self {
        color
    }
}

impl Pixel for [u8; 4] {
    const ZERO: Self = [0; 4];

    #[inline(always)]
    fn load(self) -> [f32; 4] {
        lanes::from_bytes(self)
    }

    #[inline(always)]
    fn store(color: [f32; 4]) -> Self {
        lanes::to_bytes(color)
    }
}

/// The steps every pixel goes through. SSE2 is part of every x86-64 processor.
#[cfg(target_arch = "x86_64")]
pub(crate) mod lanes {
    use std::arch::x86_64::*;

    #[inline(always)]
    fn array(lanes: __m128) -> [f32; 4] {
        // SAFETY: both types are 16 bytes and every bit pattern is a valid f32.
        unsafe { std::mem::transmute(lanes) }
    }

    #[inline(always)]
    fn vector(lanes: [f32; 4]) -> __m128 {
        // SAFETY: both types are 16 bytes and every bit pattern is a valid f32.
        unsafe { std::mem::transmute(lanes) }
    }

    #[inline(always)]
    pub fn from_bytes(pixel: [u8; 4]) -> [f32; 4] {
        // SAFETY: SSE2 is part of x86-64.
        unsafe {
            let zero = _mm_setzero_si128();
            let bytes = _mm_cvtsi32_si128(i32::from_le_bytes(pixel));
            let integers = _mm_unpacklo_epi16(_mm_unpacklo_epi8(bytes, zero), zero);
            array(_mm_mul_ps(
                _mm_cvtepi32_ps(integers),
                _mm_set1_ps(1.0 / 255.0),
            ))
        }
    }

    #[inline(always)]
    pub fn to_bytes(color: [f32; 4]) -> [u8; 4] {
        // SAFETY: SSE2 is part of x86-64.
        unsafe {
            // The order of the operands turns NaN into zero.
            let color = _mm_min_ps(
                _mm_max_ps(vector(color), _mm_setzero_ps()),
                _mm_set1_ps(1.0),
            );
            let integers = _mm_cvttps_epi32(_mm_add_ps(
                _mm_mul_ps(color, _mm_set1_ps(255.0)),
                _mm_set1_ps(0.5),
            ));
            let words = _mm_packs_epi32(integers, integers);
            _mm_cvtsi128_si32(_mm_packus_epi16(words, words)).to_le_bytes()
        }
    }

    #[inline(always)]
    pub fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
        let (a, b) = (vector(a), vector(b));
        // SAFETY: SSE2 is part of x86-64.
        unsafe { array(_mm_add_ps(a, _mm_mul_ps(_mm_sub_ps(b, a), _mm_set1_ps(t)))) }
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub(crate) mod lanes {
    #[inline(always)]
    pub fn from_bytes(pixel: [u8; 4]) -> [f32; 4] {
        pixel.map(|channel| channel as f32 * (1.0 / 255.0))
    }

    #[inline(always)]
    pub fn to_bytes(color: [f32; 4]) -> [u8; 4] {
        color.map(|channel| (channel.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
    }

    #[inline(always)]
    pub fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
        [0, 1, 2, 3].map(|channel| a[channel] + (b[channel] - a[channel]) * t)
    }
}

struct Buffer<P> {
    width: usize,
    height: usize,
    pixels: Vec<P>,
}

impl<P> Buffer<P> {
    fn view(&self) -> View<'_, P> {
        View {
            width: self.width,
            height: self.height,
            pixels: &self.pixels,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct View<'a, P> {
    width: usize,
    height: usize,
    pixels: &'a [P],
}

impl<'a> View<'a, [u8; 4]> {
    pub(crate) fn of(image: &'a RgbaImage) -> Self {
        Self {
            width: image.width() as usize,
            height: image.height() as usize,
            pixels: image.as_raw().as_chunks::<4>().0,
        }
    }
}

impl<P: Pixel> View<'_, P> {
    #[inline(always)]
    fn pixel(&self, x: usize, y: usize) -> [f32; 4] {
        self.pixels[y * self.width + x].load()
    }

    /// Bilinear sample at pixel-centre coordinates, clamped to the edges.
    #[inline(always)]
    pub(crate) fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        // One pixel outside is as far as the clamped edge matters, and keeps the integers small.
        let (right, bottom) = (self.width as i32 - 1, self.height as i32 - 1);
        let x = (x - 0.5).max(-1.0).min(right as f32 + 1.0);
        let y = (y - 0.5).max(-1.0).min(bottom as f32 + 1.0);
        let (xi, yi) = (whole(x), whole(y));
        let (tx, ty) = (x - xi as f32, y - yi as f32);
        let left = xi.max(0) as usize;
        let next = (xi + 1).min(right) as usize;
        let above = yi.max(0) as usize * self.width;
        let below = (yi + 1).min(bottom) as usize * self.width;
        let row = |start: usize| {
            lanes::mix(
                self.pixels[start + left.min(self.width - 1)].load(),
                self.pixels[start + next].load(),
                tx,
            )
        };
        lanes::mix(
            row(above.min(self.pixels.len() - self.width)),
            row(below),
            ty,
        )
    }

    /// Whether a place lies within the picture.
    #[inline(always)]
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= 0.0 && y >= 0.0 && x <= self.width as f32 && y <= self.height as f32
    }

    fn largest_side(&self) -> f32 {
        self.width.max(self.height) as f32
    }
}

/// Hands the rows of a picture to all CPU threads, in small parts because the cores differ in speed.
pub(crate) fn for_each_row<T: Send>(
    pixels: &mut [T],
    row_length: usize,
    row: impl Fn(usize, &mut [T]) + Sync,
) {
    if row_length == 0 || pixels.is_empty() {
        return;
    }
    // A small picture is done before more threads have woken.
    const THREAD_BYTES: usize = 256 * 1024;
    let threads = worker_pool::threads().min(std::mem::size_of_val(pixels).div_ceil(THREAD_BYTES));
    let rows = (pixels.len() / row_length).div_ceil(threads * 4).max(1);
    let parts = std::sync::Mutex::new(pixels.chunks_mut(rows * row_length).enumerate());
    let work = || loop {
        let part = parts.lock().ok().and_then(|mut parts| parts.next());
        let Some((index, part)) = part else {
            break;
        };
        for (offset, pixels) in part.chunks_mut(row_length).enumerate() {
            row(index * rows + offset, pixels);
        }
    };
    worker_pool::run(threads, &work);
}

/// Computes every output pixel from its coordinates, across all CPU threads.
fn map<T: Pixel>(
    width: usize,
    height: usize,
    pixel: impl Fn(usize, usize) -> [f32; 4] + Sync,
) -> Buffer<T> {
    let mut pixels = vec![T::ZERO; width * height];
    for_each_row(&mut pixels, width, |y, row| {
        for (x, value) in row.iter_mut().enumerate() {
            *value = T::store(pixel(x, y));
        }
    });
    Buffer {
        width,
        height,
        pixels,
    }
}

/// Values that depend on one coordinate only, computed once.
fn table<T>(length: usize, value: impl Fn(f32) -> T) -> Vec<T> {
    (0..length).map(|index| value(index as f32 + 0.5)).collect()
}

/// Computes every output pixel from the source pixel at the same place.
fn point<S: Pixel, T: Pixel>(
    source: View<'_, S>,
    pixel: impl Fn([f32; 4], usize, usize) -> [f32; 4] + Sync,
) -> Buffer<T> {
    map(source.width, source.height, |x, y| {
        pixel(source.pixel(x, y), x, y)
    })
}

/// Computes every output pixel from another place in the source.
fn warp<S: Pixel, T: Pixel>(
    source: View<'_, S>,
    place: impl Fn(f32, f32) -> (f32, f32) + Sync,
) -> Buffer<T> {
    map(source.width, source.height, |x, y| {
        let (x, y) = place(x as f32 + 0.5, y as f32 + 0.5);
        source.sample(x, y)
    })
}

fn luminance(color: [f32; 4]) -> f32 {
    0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2]
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn with_rgb(color: [f32; 4], rgb: [f32; 3]) -> [f32; 4] {
    [rgb[0], rgb[1], rgb[2], color[3]]
}

/// `floor` as an integer. Without SSE4.1 `f32::floor` is a function call.
#[inline(always)]
pub(crate) fn whole(value: f32) -> i32 {
    let truncated = value as i32;
    truncated - i32::from(value < truncated as f32)
}

/// `rem_euclid` for a positive period, without its function call.
#[inline(always)]
fn wrap(value: f32, period: f32) -> f32 {
    value - whole(value / period) as f32 * period
}

/// The angle of a direction within 0.0003 radians, for telling sectors apart.
#[inline(always)]
fn rough_angle(dy: f32, dx: f32) -> f32 {
    let (long, short) = (dx.abs().max(dy.abs()), dx.abs().min(dy.abs()));
    let ratio = short / long.max(f32::MIN_POSITIVE);
    let square = ratio * ratio;
    let mut angle =
        ((-0.046_496_475 * square + 0.159_314_22) * square - 0.327_622_76) * square * ratio + ratio;
    if dy.abs() > dx.abs() {
        angle = PI / 2.0 - angle;
    }
    if dx < 0.0 {
        angle = PI - angle;
    }
    angle.copysign(dy)
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|channel| a[channel] + (b[channel] - a[channel]) * t)
}

fn rgb(color: [f32; 4]) -> [f32; 3] {
    [color[0], color[1], color[2]]
}

/// Screen blend, used by the generated overlays.
fn screen(base: [f32; 3], light: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|channel| 1.0 - (1.0 - base[channel]) * (1.0 - light[channel]))
}

fn hash(x: i64, y: i64, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    h as f32 / 4_294_967_296.0
}

fn noise(x: f32, y: f32, seed: u32) -> f32 {
    NoiseField::new(&[x], &[y], seed).at(0, 0)
}

/// Smooth noise for a grid of places, with the random corners computed once.
struct NoiseField {
    across: Vec<(usize, f32)>,
    down: Vec<(usize, f32)>,
    corners: Vec<f32>,
    columns: usize,
}

impl NoiseField {
    /// The places must be in ascending order.
    fn new(xs: &[f32], ys: &[f32], seed: u32) -> Self {
        let axis = |places: &[f32]| {
            let first = places.first().map_or(0, |place| whole(*place));
            let cells: Vec<(usize, f32)> = places
                .iter()
                .map(|place| {
                    let cell = whole(*place);
                    let within = smoothstep(0.0, 1.0, place - cell as f32);
                    ((cell - first) as usize, within)
                })
                .collect();
            let count = cells.last().map_or(0, |(cell, _)| cell + 2);
            (i64::from(first), cells, count)
        };
        let (first_x, across, columns) = axis(xs);
        let (first_y, down, rows) = axis(ys);
        let corners = (0..rows * columns)
            .map(|index| {
                let (column, row) = ((index % columns) as i64, (index / columns) as i64);
                hash(first_x + column, first_y + row, seed)
            })
            .collect();
        Self {
            across,
            down,
            corners,
            columns,
        }
    }

    #[inline(always)]
    fn at(&self, x: usize, y: usize) -> f32 {
        let ((column, tx), (row, ty)) = (self.across[x], self.down[y]);
        let edge = |start: usize| {
            let left = self.corners[start];
            left + (self.corners[start + 1] - left) * tx
        };
        let top = edge(row * self.columns + column);
        top + (edge((row + 1) * self.columns + column) - top) * ty
    }
}

/// A blurred picture, kept at a fraction of the source size when the blur hides the difference.
struct Blurred {
    buffer: Buffer<[f32; 4]>,
    factor: f32,
}

impl Blurred {
    #[inline(always)]
    fn pixel(&self, x: usize, y: usize) -> [f32; 4] {
        self.buffer.view().sample(
            (x as f32 + 0.5) / self.factor,
            (y as f32 + 0.5) / self.factor,
        )
    }
}

/// Blur with radius in pixels. Large radii blur a box-averaged reduced copy.
fn blur<S: Pixel>(source: View<'_, S>, radius: f32) -> Blurred {
    let factor = (radius / 3.0).floor() as usize;
    if factor < 2 {
        return Blurred {
            buffer: blur_full(source, radius),
            factor: 1.0,
        };
    }
    let (width, height) = (
        source.width.div_ceil(factor),
        source.height.div_ceil(factor),
    );
    let reduced: Buffer<[f32; 4]> = map(width, height, |x, y| {
        let mut sum = [0.0; 4];
        let mut count = 0.0;
        for sy in y * factor..((y + 1) * factor).min(source.height) {
            for sx in x * factor..((x + 1) * factor).min(source.width) {
                let pixel = source.pixel(sx, sy);
                for channel in 0..3 {
                    sum[channel] += pixel[channel] * pixel[3];
                }
                sum[3] += pixel[3];
                count += 1.0;
            }
        }
        let alpha = sum[3] / count;
        if sum[3] > 0.0 {
            [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3], alpha]
        } else {
            [0.0; 4]
        }
    });
    Blurred {
        buffer: blur_full(reduced.view(), radius / factor as f32),
        factor: factor as f32,
    }
}

/// Separable box blur on premultiplied colors; three passes each way approximate a Gaussian.
fn blur_full<S: Pixel>(source: View<'_, S>, radius: f32) -> Buffer<[f32; 4]> {
    if radius <= 0.0 {
        return point(source, |color, _, _| color);
    }
    let mut buffer: Buffer<[f32; 4]> = point(source, |color, _, _| {
        [
            color[0] * color[3],
            color[1] * color[3],
            color[2] * color[3],
            color[3],
        ]
    });
    for _ in 0..2 {
        buffer = transpose(&box_rows(&buffer, radius));
    }
    point(buffer.view(), |color, _, _| {
        if color[3] > 0.0 {
            [
                color[0] / color[3],
                color[1] / color[3],
                color[2] / color[3],
                color[3],
            ]
        } else {
            color
        }
    })
}

/// Filters each row three times with a box.
fn box_rows(source: &Buffer<[f32; 4]>, radius: f32) -> Buffer<[f32; 4]> {
    let width = source.width;
    let mut pixels = vec![[0.0; 4]; source.pixels.len()];
    for_each_row(&mut pixels, width, |y, output| {
        let mut once = vec![[0.0; 4]; width];
        box_row(&source.pixels[y * width..(y + 1) * width], output, radius);
        box_row(output, &mut once, radius);
        box_row(&once, output, radius);
    });
    Buffer {
        width,
        height: source.height,
        pixels,
    }
}

/// Box filter with a sliding window sum. The pixels at both ends of the window
/// count for the fraction of the radius that covers them.
fn box_row(row: &[[f32; 4]], output: &mut [[f32; 4]], radius: f32) {
    let width = row.len();
    let (radius, edge) = (radius.floor() as usize, radius.fract());
    let add = |sum: &mut [f32; 4], pixel: [f32; 4], weight: f32| {
        for channel in 0..4 {
            sum[channel] += pixel[channel] * weight;
        }
    };
    let mut sum = [0.0f32; 4];
    for pixel in &row[..radius.min(width)] {
        add(&mut sum, *pixel, 1.0);
    }
    for (x, output) in output.iter_mut().enumerate() {
        if x + radius < width {
            add(&mut sum, row[x + radius], 1.0);
        }
        let mut count = ((x + radius + 1).min(width) - x.saturating_sub(radius)) as f32;
        let mut window = sum;
        if x > radius {
            add(&mut sum, row[x - radius - 1], -1.0);
            add(&mut window, row[x - radius - 1], edge - 1.0);
            count += edge;
        }
        if x + radius + 1 < width {
            add(&mut window, row[x + radius + 1], edge);
            count += edge;
        }
        *output = window.map(|value| value / count);
    }
}

fn transpose(source: &Buffer<[f32; 4]>) -> Buffer<[f32; 4]> {
    map(source.height, source.width, |x, y| {
        source.pixels[x * source.width + y]
    })
}

/// Sobel gradient of luminance.
struct Gradient {
    width: usize,
    luminance: Vec<f32>,
}

impl Gradient {
    fn new<S: Pixel>(source: View<'_, S>) -> Self {
        let width = source.width;
        let mut values = vec![0.0; source.pixels.len()];
        for_each_row(&mut values, width, |y, row| {
            for (value, pixel) in row.iter_mut().zip(&source.pixels[y * width..]) {
                *value = luminance(pixel.load());
            }
        });
        Self {
            width,
            luminance: values,
        }
    }

    #[inline(always)]
    fn at(&self, x: usize, y: usize) -> (f32, f32) {
        let start = y * self.width;
        let last = self.luminance.len() - self.width;
        let columns = (x.saturating_sub(1), x, (x + 1).min(self.width - 1));
        let row = |start: usize| {
            let row = &self.luminance[start..start + self.width];
            (row[columns.0], row[columns.1], row[columns.2])
        };
        let above = row(start.saturating_sub(self.width));
        let middle = row(start);
        let below = row((start + self.width).min(last));
        (
            above.2 + 2.0 * middle.2 + below.2 - above.0 - 2.0 * middle.0 - below.0,
            below.0 + 2.0 * below.1 + below.2 - above.0 - 2.0 * above.1 - above.2,
        )
    }
}

fn hue_rotate(color: [f32; 3], radians: f32) -> [f32; 3] {
    let (sin, cos) = radians.sin_cos();
    let m = [
        [
            0.213 + cos * 0.787 - sin * 0.213,
            0.715 - cos * 0.715 - sin * 0.715,
            0.072 - cos * 0.072 + sin * 0.928,
        ],
        [
            0.213 - cos * 0.213 + sin * 0.143,
            0.715 + cos * 0.285 + sin * 0.140,
            0.072 - cos * 0.072 - sin * 0.283,
        ],
        [
            0.213 - cos * 0.213 - sin * 0.787,
            0.715 - cos * 0.715 + sin * 0.715,
            0.072 + cos * 0.928 + sin * 0.072,
        ],
    ];
    m.map(|row| (row[0] * color[0] + row[1] * color[1] + row[2] * color[2]).clamp(0.0, 1.0))
}

fn saturate(color: [f32; 3], amount: f32) -> [f32; 3] {
    let gray = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
    color.map(|channel| (gray + (channel - gray) * amount).clamp(0.0, 1.0))
}

fn sepia(color: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = color;
    [
        (0.393 * r + 0.769 * g + 0.189 * b).min(1.0),
        (0.349 * r + 0.686 * g + 0.168 * b).min(1.0),
        (0.272 * r + 0.534 * g + 0.131 * b).min(1.0),
    ]
}

/// Applies an enabled effect chain to an image at output time `seconds`.
pub fn apply_chain(image: &RgbaImage, chain: &[ResolvedEffect], seconds: f64) -> RgbaImage {
    let seconds = seconds as f32;
    if !chain.is_empty() {
        if let Some(affected) = gpu::apply_chain(image, chain, seconds) {
            return affected;
        }
    }
    let source = View::of(image);
    let affected: Buffer<[u8; 4]> = match chain {
        [] => return image.clone(),
        [effect] => apply(source, effect, seconds),
        [first, middle @ .., last] => {
            let mut buffer: Buffer<[f32; 4]> = apply(source, first, seconds);
            for effect in middle {
                buffer = apply(buffer.view(), effect, seconds);
            }
            apply(buffer.view(), last, seconds)
        }
    };
    RgbaImage::from_raw(
        image.width(),
        image.height(),
        affected.pixels.into_flattened(),
    )
    .expect("buffer dimensions match its pixels")
}

/// The blur radius in pixels of an effect that needs a blurred picture.
fn blur_radius(effect: &ResolvedEffect, side: f32) -> Option<f32> {
    matches!(effect.kind, EffectKind::Blur | EffectKind::EdgeBlur)
        .then(|| effect.number(0) * 0.03 * side / 2.0)
}

/// Everything about an effect that depends on the time, for both the CPU and the graphics card.
/// Phases stay within one turn, because shaders lose precision with large angles.
fn moment(effect: &ResolvedEffect, t: f32, w: f32, h: f32) -> [[f32; 4]; 8] {
    let n = |index| effect.number(index);
    let side = w.max(h);
    let turn = |phase: f32| phase.rem_euclid(TAU);
    let mut moment = [[0.0; 4]; 8];
    match effect.kind {
        EffectKind::ColorBlobs => {
            let time = t * n(1) * 2.0;
            for index in 0..4 {
                let number = index as f32;
                let phase = number * 1.7;
                moment[index][0] = 0.5 + 0.35 * (time * (0.6 + number * 0.13) + phase).sin();
                moment[index][1] = 0.5 + 0.35 * (time * (0.5 + number * 0.17) + phase * 1.3).cos();
                moment[index + 4][..3].copy_from_slice(&hue_rotate(
                    [1.0, 0.25, 0.25],
                    number * TAU / 4.0 + time * 0.3,
                ));
            }
        }
        EffectKind::Kaleidoscope1 | EffectKind::Kaleidoscope2 => moment[0][0] = turn(t * n(0)),
        EffectKind::OldFilm => {
            let frame = (t * 24.0) as i64;
            moment[0][0] = (hash(frame, 1, 3) - 0.5) * n(5) * h;
            moment[0][1] = 1.0 + (hash(frame, 2, 3) - 0.5) * n(4) * 0.4;
            moment[0][2] = frame as f32;
            // At most six scratches; the others stay far outside the picture.
            for (index, position) in moment[1..3].as_flattened_mut().iter_mut().enumerate() {
                let scratch = index as i64;
                let visible =
                    scratch < (n(2) * 6.0).round() as i64 && hash(frame, scratch, 5) < 0.7;
                *position = if visible {
                    hash(frame, scratch, 7) * w
                } else {
                    -1e6
                };
            }
        }
        EffectKind::Picasso => moment[0][0] = t * n(0),
        EffectKind::Plasma => {
            let time = t * n(1) * 3.0;
            moment[0][0] = turn(time);
            moment[0][1] = turn(time * 0.7);
        }
        EffectKind::RadialBlur => {
            let time = t * n(1) * 2.0;
            moment[0][0] = w / 2.0 + 0.1 * w * time.sin();
            moment[0][1] = h / 2.0 + 0.1 * h * time.cos();
        }
        EffectKind::RippleCenter => moment[0][0] = turn(t * n(0) * 6.0),
        EffectKind::RippleSide => moment[0][0] = turn(t * n(0) * 4.0),
        EffectKind::Shake => {
            let rate = t * (1.0 + n(0) * 20.0);
            let amplitude = n(1) * 0.03 * side;
            moment[0][0] = (noise(rate, 0.5, 17) - 0.5) * 2.0 * amplitude;
            moment[0][1] = (noise(0.5, rate, 19) - 0.5) * 2.0 * amplitude;
        }
        EffectKind::Stars => {
            // Stars stream outwards: depth wraps every unit of travel.
            let travel = t * n(0) * 0.02;
            for (layer, depth) in moment[0][..3].iter_mut().enumerate() {
                *depth = (travel + layer as f32 / 3.0).fract();
            }
        }
        EffectKind::Strobe => {
            let rate = 0.5 + n(0) * 10.0;
            let cycle = (t * rate).floor();
            let jitter = (hash(cycle as i64, 3, 29) - 0.5) * n(3);
            let phase = (t * rate).fract() + jitter;
            moment[0][0] = f32::from(phase.rem_euclid(1.0) < n(1));
        }
        _ => {}
    }
    moment
}

fn apply<S: Pixel, T: Pixel>(source: View<'_, S>, effect: &ResolvedEffect, t: f32) -> Buffer<T> {
    let (width, height) = (source.width, source.height);
    let (w, h) = (width as f32, height as f32);
    let side = source.largest_side();
    let scale = side / 1920.0;
    let (cx, cy) = (w / 2.0, h / 2.0);
    let half_diagonal = (cx * cx + cy * cy).sqrt().max(1.0);
    let n = |index| effect.number(index);
    let moment = moment(effect, t, w, h);
    let now = moment[0];
    match effect.kind {
        EffectKind::AlphaAdjust => point(source, |c, _, _| [c[0], c[1], c[2], c[3] * n(0)]),
        EffectKind::AdjustColor => point(source, |c, _, _| {
            let rotated = hue_rotate(rgb(c), n(0));
            let saturated = saturate(rotated, n(1));
            with_rgb(
                c,
                saturated.map(|channel| {
                    (((channel + n(2)).clamp(0.0, 1.0) - 0.5) * n(3) + 0.5).clamp(0.0, 1.0)
                }),
            )
        }),
        EffectKind::RgbAdjust => point(source, |c, _, _| {
            [c[0] * n(0), c[1] * n(1), c[2] * n(2), c[3]]
        }),
        EffectKind::Blur => {
            let blurred = blur(source, blur_radius(effect, side).unwrap_or(0.0));
            map(width, height, |x, y| blurred.pixel(x, y))
        }
        EffectKind::CrtMonitor => {
            let cell = (n(1) * scale * 2.0).max(1.0);
            let scan = table(height, |y| {
                0.65 + 0.35 * (PI * ((y - 0.5) % cell) / cell).sin()
            });
            let mask = table(width, |x| {
                let mut mask = [0.75; 3];
                mask[(((x - 0.5) / (cell / 3.0)) as usize) % 3] = 1.0;
                mask
            });
            point(source, |c, x, y| {
                with_rgb(
                    c,
                    [0, 1, 2].map(|index| (c[index] * mask[x][index] * scan[y] * n(0)).min(1.0)),
                )
            })
        }
        EffectKind::ColorBlobs => {
            // The falloff exp(-(dx^2 + dy^2)) is the product of one factor per axis.
            let falloff = |length: usize, center: f32| {
                table(length, |place| {
                    (-(place / length as f32 - center).powi(2) / 0.06).exp()
                })
            };
            let blobs: Vec<(Vec<f32>, Vec<f32>, [f32; 3])> = (0..4)
                .map(|index| {
                    let [across, down, ..] = moment[index];
                    let color = rgb(moment[index + 4]);
                    (falloff(width, across), falloff(height, down), color)
                })
                .collect();
            point(source, |c, x, y| {
                let mut light = [0.0; 3];
                for (across, down, color) in &blobs {
                    let weight = across[x] * down[y];
                    light = screen(light, color.map(|channel| channel * weight));
                }
                with_rgb(c, mix3(rgb(c), screen(rgb(c), light), n(0)))
            })
        }
        EffectKind::ColorFilter => {
            let filter = effect.color(0);
            point(source, |c, _, _| {
                [c[0] * filter[0], c[1] * filter[1], c[2] * filter[2], c[3]]
            })
        }
        EffectKind::ColorInvert => {
            point(source, |c, _, _| [1.0 - c[0], 1.0 - c[1], 1.0 - c[2], c[3]])
        }
        EffectKind::ColorKey => {
            let key = effect.color(0);
            let tolerance = n(1);
            point(source, |c, _, _| {
                let distance =
                    ((c[0] - key[0]).powi(2) + (c[1] - key[1]).powi(2) + (c[2] - key[2]).powi(2))
                        .sqrt()
                        / 3f32.sqrt();
                [
                    c[0],
                    c[1],
                    c[2],
                    c[3] * smoothstep(tolerance * 0.5, tolerance, distance),
                ]
            })
        }
        EffectKind::ColorPosterize => {
            let (levels, gamma) = (n(0).max(1.0), n(1));
            // Each level starts at one brightness and has one result.
            let steps = 1..levels.ceil() as usize;
            let starts: Vec<f32> = steps
                .map(|level| (level as f32 / levels).powf(1.0 / gamma))
                .collect();
            let results: Vec<f32> = (0..=starts.len())
                .map(|level| {
                    ((level as f32).min(levels - 1.0) / (levels - 1.0).max(1.0)).powf(1.0 / gamma)
                })
                .collect();
            point(source, |c, _, _| {
                with_rgb(
                    c,
                    rgb(c)
                        .map(|channel| results[starts.partition_point(|start| *start <= channel)]),
                )
            })
        }
        EffectKind::ColorSwap => {
            let (tolerance, from, to) = (n(0), effect.color(1), effect.color(2));
            point(source, |c, _, _| {
                let distance = ((c[0] - from[0]).powi(2)
                    + (c[1] - from[1]).powi(2)
                    + (c[2] - from[2]).powi(2))
                .sqrt()
                    / 3f32.sqrt();
                let weight = 1.0 - smoothstep(tolerance * 0.5, tolerance, distance);
                with_rgb(
                    c,
                    [0, 1, 2].map(|index| {
                        (c[index] + (to[index] - from[index]) * weight).clamp(0.0, 1.0)
                    }),
                )
            })
        }
        EffectKind::Dots => {
            let cell = ((6.0 + 18.0 * n(0)) * scale).max(2.0);
            map(width, height, |x, y| {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let (ix, iy) = ((px / cell).floor(), (py / cell).floor());
                let center = ((ix + 0.5) * cell, (iy + 0.5) * cell);
                let color = source.sample(center.0.min(w - 0.5), center.1.min(h - 0.5));
                let lum = luminance(color);
                let radius = cell * 0.5 * lum.sqrt() * 1.15;
                let distance = ((px - center.0).powi(2) + (py - center.1).powi(2)).sqrt();
                let coverage = 1.0 - smoothstep(radius - 0.75, radius + 0.75, distance);
                let dot = mix3([lum; 3], rgb(color), n(1));
                [
                    dot[0] * coverage,
                    dot[1] * coverage,
                    dot[2] * coverage,
                    color[3],
                ]
            })
        }
        EffectKind::EdgeBlur => {
            let blurred = blur(source, blur_radius(effect, side).unwrap_or(0.0));
            let inner = 1.0 - n(1);
            map(width, height, |x, y| {
                let distance = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2))
                    .sqrt()
                    / half_diagonal;
                let weight = smoothstep(inner - 0.25, inner + 0.25, distance);
                let sharp = source.pixel(x, y);
                if weight == 0.0 {
                    return sharp;
                }
                lanes::mix(sharp, blurred.pixel(x, y), weight)
            })
        }
        EffectKind::EdgeOutline => {
            let gradient = Gradient::new(source);
            map(width, height, |x, y| {
                let c = source.pixel(x, y);
                let (gx, gy) = gradient.at(x, y);
                let edge = ((gx * gx + gy * gy).sqrt() * 2.0).min(1.0);
                let base = mix3([luminance(c); 3], rgb(c), n(1));
                with_rgb(
                    c,
                    base.map(|channel| channel * (1.0 - edge * (0.5 + n(0))))
                        .map(|value| value.max(0.0)),
                )
            })
        }
        EffectKind::Emboss => {
            let light = (n(0) * 2.0 - 1.0, n(1) * 2.0 - 1.0);
            let gradient = Gradient::new(source);
            map(width, height, |x, y| {
                let (gx, gy) = gradient.at(x, y);
                let value = (0.5 + (gx * light.0 + gy * light.1) * 0.5).clamp(0.0, 1.0);
                with_rgb(source.pixel(x, y), [value; 3])
            })
        }
        EffectKind::GrayInvert => point(source, |c, _, _| with_rgb(c, [1.0 - luminance(c); 3])),
        EffectKind::Halftone => {
            let cell = (8.0 * scale).max(3.0);
            let softness = (1.0 - n(0)) * cell * 0.3 + 0.5;
            let (gcr, ucr) = (n(1), n(2));
            let angles = [15f32, 75.0, 0.0, 45.0].map(|degrees| degrees.to_radians().sin_cos());
            map(width, height, |x, y| {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let c = source.pixel(x, y);
                let (mut cyan, mut magenta, mut yellow) = (1.0 - c[0], 1.0 - c[1], 1.0 - c[2]);
                let black = (cyan.min(magenta).min(yellow) * gcr).min(1.0);
                cyan = (cyan - black * ucr).max(0.0);
                magenta = (magenta - black * ucr).max(0.0);
                yellow = (yellow - black * ucr).max(0.0);
                let coverage = |ink: f32, (sin, cos): (f32, f32)| {
                    let (u, v) = (px * cos + py * sin, -px * sin + py * cos);
                    let (fu, fv) = (
                        u / cell - (u / cell).floor() - 0.5,
                        v / cell - (v / cell).floor() - 0.5,
                    );
                    let distance = (fu * fu + fv * fv).sqrt() * cell;
                    let radius = ink.sqrt() * cell * 0.7;
                    1.0 - smoothstep(radius - softness, radius + softness, distance)
                };
                let k = coverage(black, angles[3]);
                [
                    (1.0 - coverage(cyan, angles[0])) * (1.0 - k),
                    (1.0 - coverage(magenta, angles[1])) * (1.0 - k),
                    (1.0 - coverage(yellow, angles[2])) * (1.0 - k),
                    c[3],
                ]
            })
        }
        EffectKind::HeatSignature => {
            const STOPS: [[f32; 3]; 6] = [
                [0.0, 0.0, 0.0],
                [0.1, 0.0, 0.6],
                [0.7, 0.0, 0.7],
                [1.0, 0.1, 0.0],
                [1.0, 0.9, 0.0],
                [1.0, 1.0, 1.0],
            ];
            point(source, |c, _, _| {
                let position = luminance(c).clamp(0.0, 1.0) * 5.0;
                let index = (position.floor() as usize).min(4);
                with_rgb(
                    c,
                    mix3(STOPS[index], STOPS[index + 1], position - index as f32),
                )
            })
        }
        EffectKind::Hexagon => {
            let size = (n(0) * scale).max(2.0) / 2.0;
            map(width, height, |x, y| {
                // Pointy-top axial coordinates, rounded to the nearest hexagon.
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let q = (3f32.sqrt() / 3.0 * px - py / 3.0) / size;
                let r = (2.0 / 3.0 * py) / size;
                let (mut rx, mut ry, rz) = (q.round(), r.round(), (-q - r).round());
                let (dx, dy, dz) = ((rx - q).abs(), (ry - r).abs(), (rz + q + r).abs());
                if dx > dy && dx > dz {
                    rx = -ry - rz;
                } else if dy > dz {
                    ry = -rx - rz;
                }
                let center_x = size * 3f32.sqrt() * (rx + ry / 2.0);
                let center_y = size * 1.5 * ry;
                source.sample(center_x.clamp(0.5, w - 0.5), center_y.clamp(0.5, h - 0.5))
            })
        }
        EffectKind::ImageDistortion => {
            let power = n(0);
            let radius = cx.min(cy);
            warp(source, |x, y| {
                let (dx, dy) = ((x - cx) / radius, (y - cy) / radius);
                let distance = (dx * dx + dy * dy).sqrt();
                if distance >= 1.0 || distance == 0.0 {
                    return (x, y);
                }
                let factor = distance.powf(power) / distance;
                (cx + dx * factor * radius, cy + dy * factor * radius)
            })
        }
        EffectKind::Kaleidoscope1 | EffectKind::Kaleidoscope2 => {
            let sides = n(1).max(2.0);
            let segment = TAU / sides;
            let center = (cx + n(2) * cx, cy + n(3) * cy);
            let spin = now[0];
            let rings = effect.kind == EffectKind::Kaleidoscope2;
            // Turning a direction back by its sector gives the folded angle without a sine per pixel.
            let first = whole((spin - PI) / segment) - 1;
            let turns: Vec<(f32, f32)> = (0..sides.ceil() as i32 + 3)
                .map(|index| (spin - (first + index) as f32 * segment).sin_cos())
                .collect();
            let turn = |sector: i32| turns[((sector - first) as usize).min(turns.len() - 1)];
            let (mirror_sin, mirror_cos) = segment.sin_cos();
            let (ring_sin, ring_cos) = (-spin * 2.0).sin_cos();
            map(width, height, |x, y| {
                let (dx, dy) = (x as f32 + 0.5 - center.0, y as f32 + 0.5 - center.1);
                let angle = rough_angle(dy, dx) + spin;
                let sector = whole(angle / segment);
                let (turn_sin, turn_cos) = turn(sector);
                let mut across = dx * turn_cos - dy * turn_sin;
                let mut down = dx * turn_sin + dy * turn_cos;
                if angle - sector as f32 * segment > segment / 2.0 {
                    // Mirror in the middle of the sector.
                    (across, down) = (
                        across * mirror_cos + down * mirror_sin,
                        across * mirror_sin - down * mirror_cos,
                    );
                }
                if rings {
                    // Mirror the distance too, so the pattern repeats in rings.
                    let radius = (dx * dx + dy * dy).sqrt().max(1e-6);
                    let period = side * 0.25;
                    let phase = wrap(radius / period, 2.0);
                    let shrink = if phase > 1.0 { 2.0 - phase } else { phase } * period / radius;
                    (across, down) = (
                        (across * ring_cos - down * ring_sin) * shrink,
                        (across * ring_sin + down * ring_cos) * shrink,
                    );
                }
                let (sx, sy) = (center.0 + across, center.1 + down);
                // Mirror-repeat outside the image.
                let fold = |value: f32, limit: f32| {
                    let phase = wrap(value, limit * 2.0);
                    if phase > limit {
                        limit * 2.0 - phase
                    } else {
                        phase
                    }
                };
                source.sample(fold(sx, w), fold(sy, h))
            })
        }
        EffectKind::LensDistortion => {
            let strength = 0.25 * n(0);
            let spread = 0.06 * n(1);
            let strengths =
                [-1.0, 0.0, 1.0].map(|offset: f32| strength * (1.0 + offset * spread * 4.0));
            map(width, height, |x, y| {
                let (dx, dy) = (
                    (x as f32 + 0.5 - cx) / half_diagonal,
                    (y as f32 + 0.5 - cy) / half_diagonal,
                );
                let r2 = dx * dx + dy * dy;
                let bend = |k: f32| {
                    let factor = (1.0 + k * 0.5) / (1.0 + k * r2) * half_diagonal;
                    let (x, y) = (cx + dx * factor, cy + dy * factor);
                    if source.contains(x, y) {
                        source.sample(x, y)
                    } else {
                        [0.0; 4]
                    }
                };
                let green = bend(strengths[1]);
                if spread == 0.0 {
                    return green;
                }
                [
                    bend(strengths[0])[0],
                    green[1],
                    bend(strengths[2])[2],
                    green[3],
                ]
            })
        }
        EffectKind::OldFilm => {
            let [jitter, flicker, frame, _] = now;
            let frame = frame as u32;
            let scratches = table(width, |x| {
                moment[1..3]
                    .iter()
                    .flatten()
                    .any(|position| (x - position).abs() < 0.75 * scale.max(1.0))
            });
            let vignette = 1.0 - n(3);
            map(width, height, |x, y| {
                let c = source.sample(x as f32 + 0.5, y as f32 + 0.5 + jitter);
                let mut color = mix3(rgb(c), sepia(rgb(c)), n(0));
                let grain = (hash(x as i64, y as i64, frame) - 0.5) * n(1) * 0.35;
                let distance = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2))
                    .sqrt()
                    / half_diagonal;
                let shade = 1.0 - smoothstep(vignette * 0.8, vignette * 0.8 + 0.6, distance) * 0.8;
                color = color.map(|channel| ((channel + grain) * flicker * shade).clamp(0.0, 1.0));
                if scratches[x] {
                    color = mix3(color, [0.9; 3], 0.6);
                }
                with_rgb(c, color)
            })
        }
        EffectKind::Picasso => {
            let time = now[0];
            let amplitude = 0.006 * side;
            let frequency = 8.0 / side;
            let places =
                |length: usize, offset: f32| table(length, |place| place * frequency + offset);
            let across = NoiseField::new(&places(width, time), &places(height, 0.0), 11);
            let down = NoiseField::new(&places(width, 0.0), &places(height, time), 13);
            map(width, height, |x, y| {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let ox = (across.at(x, y) - 0.5) * 2.0 * amplitude;
                let oy = (down.at(x, y) - 0.5) * 2.0 * amplitude;
                let c = source.sample(px + ox, py + oy);
                let painted =
                    saturate(rgb(c), 1.3).map(|channel| whole(channel * 6.0 + 0.5) as f32 / 6.0);
                with_rgb(c, painted)
            })
        }
        EffectKind::Pixelize => {
            let block = (n(0) * 0.06 * side).max(1.0);
            map(width, height, |x, y| {
                let bx = ((x as f32 / block).floor() + 0.5) * block;
                let by = ((y as f32 / block).floor() + 0.5) * block;
                source.sample(bx.min(w - 0.5), by.min(h - 0.5))
            })
        }
        EffectKind::Plasma => {
            let [time, slow, ..] = now;
            let across = table(width, |x| (x / side * 8.0 + time).sin());
            let down = table(height, |y| (y / side * 8.0 * 1.3 - slow).sin());
            let (third_sin, third_cos) = (TAU / 3.0).sin_cos();
            point(source, |c, x, y| {
                let (u, v) = ((x as f32 + 0.5) / side * 8.0, (y as f32 + 0.5) / side * 8.0);
                let value = across[x]
                    + down[y]
                    + ((u + v) * 0.7 + slow).sin()
                    + ((u * u + v * v).sqrt() * 0.9 - time).sin();
                let (sin, cos) = (value * PI / 2.0).sin_cos();
                let plasma = [
                    sin,
                    sin * third_cos + cos * third_sin,
                    sin * third_cos - cos * third_sin,
                ]
                .map(|channel| channel * 0.5 + 0.5);
                with_rgb(c, mix3(rgb(c), screen(rgb(c), plasma), n(0)))
            })
        }
        EffectKind::RadialBlur => {
            let center = (now[0], now[1]);
            let iterations = n(2).round().max(1.0) as usize;
            let decay = n(3);
            let steps: Vec<(f32, f32)> = (1..iterations)
                .map(|step| {
                    let distance = step as f32 / iterations as f32 * 0.15;
                    (distance, decay.powi(step as i32))
                })
                .collect();
            let total = 1.0 + steps.iter().map(|(_, weight)| weight).sum::<f32>();
            let streaks = |px: f32, py: f32| {
                let mut sum = [0.0; 4];
                for &(k, weight) in &steps {
                    let sample = source.sample(px + (center.0 - px) * k, py + (center.1 - py) * k);
                    for channel in 0..4 {
                        sum[channel] += sample[channel] * weight;
                    }
                }
                sum
            };
            // The streaks hide the detail of a reduced copy, except close to the center.
            let reduced = Blurred {
                buffer: map(width.div_ceil(3), height.div_ceil(3), |x, y| {
                    streaks(x as f32 * 3.0 + 1.5, y as f32 * 3.0 + 1.5)
                }),
                factor: 3.0,
            };
            let sharp_radius = 8.0 / 0.15;
            map(width, height, |x, y| {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let (dx, dy) = (px - center.0, py - center.1);
                let sum = if dx * dx + dy * dy < sharp_radius * sharp_radius {
                    streaks(px, py)
                } else {
                    reduced.pixel(x, y)
                };
                let c = source.pixel(x, y);
                let blurred = [0, 1, 2, 3].map(|channel| (sum[channel] + c[channel]) / total);
                lanes::mix(c, blurred, n(0))
            })
        }
        EffectKind::RippleCenter => {
            // One value per pixel of distance; a wave is far longer than that.
            let offsets: Vec<f32> = (0..half_diagonal as usize + 3)
                .map(|radius| (radius as f32 / side * 80.0 - now[0]).sin() * 0.004 * side)
                .collect();
            warp(source, |x, y| {
                let (dx, dy) = (x - cx, y - cy);
                let radius = (dx * dx + dy * dy).sqrt().max(1e-3);
                let index = whole(radius) as usize;
                let (near, far) = (offsets[index], offsets[index + 1]);
                let offset = near + (far - near) * (radius - index as f32);
                (x + dx / radius * offset, y + dy / radius * offset)
            })
        }
        EffectKind::RippleSide => {
            let offsets = table(height, |y| (y / side * 40.0 + now[0]).sin() * 0.006 * side);
            map(width, height, |x, y| {
                source.sample(x as f32 + 0.5 + offsets[y], y as f32 + 0.5)
            })
        }
        EffectKind::Sepia => point(source, |c, _, _| with_rgb(c, sepia(rgb(c)))),
        EffectKind::Shake => warp(source, |x, y| (x + now[0], y + now[1])),
        EffectKind::Stars => point(source, |c, x, y| {
            let (dx, dy) = ((x as f32 + 0.5 - cx) / side, (y as f32 + 0.5 - cy) / side);
            let radius = (dx * dx + dy * dy).sqrt().max(1e-4);
            let angle = rough_angle(dy, dx);
            let mut light = 0.0f32;
            for (layer, depth) in now.into_iter().take(3).enumerate() {
                let ring = radius / (depth * depth + 0.02) * 0.4;
                let cell_angle = whole(angle / TAU * 90.0);
                let cell_ring = whole(ring * 6.0);
                let star = hash(
                    i64::from(cell_angle),
                    i64::from(cell_ring),
                    layer as u32 + 23,
                );
                if star > 0.94 {
                    let fade = smoothstep(0.0, 0.3, depth) * (1.0 - smoothstep(0.85, 1.0, depth));
                    let within = 1.0 - ((ring * 6.0).fract() - 0.5).abs() * 2.0;
                    light = light.max(within.powi(6) * fade);
                }
            }
            with_rgb(c, rgb(c).map(|channel| (channel + light * n(1)).min(1.0)))
        }),
        EffectKind::Strobe => {
            let flash = effect.color(4);
            point(source, |c, _, _| {
                if now[0] > 0.0 {
                    with_rgb(c, mix3(rgb(c), flash, n(2)))
                } else {
                    c
                }
            })
        }
        EffectKind::Tile => {
            let cells = n(0).max(1.0);
            let grid = n(1) * scale;
            map(width, height, |x, y| {
                let (cell_w, cell_h) = (w / cells, h / cells);
                let (lx, ly) = ((x as f32 + 0.5) % cell_w, (y as f32 + 0.5) % cell_h);
                if grid > 0.0
                    && (lx < grid / 2.0
                        || ly < grid / 2.0
                        || cell_w - lx < grid / 2.0
                        || cell_h - ly < grid / 2.0)
                {
                    return [0.0, 0.0, 0.0, 1.0];
                }
                source.sample(lx * cells, ly * cells)
            })
        }
        EffectKind::Toon => {
            let levels = n(0).max(1.0);
            let gradient = Gradient::new(source);
            map(width, height, |x, y| {
                let c = source.pixel(x, y);
                let (gx, gy) = gradient.at(x, y);
                let edge = smoothstep(0.35, 0.6, (gx * gx + gy * gy).sqrt());
                let toned = saturate(rgb(c), 1.0 + n(1)).map(|channel| {
                    (whole(channel * levels + 0.5) as f32 / levels).min(1.0) * (1.0 - edge)
                });
                with_rgb(c, toned)
            })
        }
        EffectKind::TwoColor => {
            let (dark, bright) = (effect.color(0), effect.color(1));
            point(source, |c, _, _| {
                with_rgb(c, mix3(dark, bright, luminance(c).clamp(0.0, 1.0)))
            })
        }
        EffectKind::Vignette => {
            let inner = n(0) / 100.0;
            point(source, |c, x, y| {
                let distance = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2))
                    .sqrt()
                    / half_diagonal;
                let shade = 1.0 - smoothstep(inner, inner + 0.5, distance);
                with_rgb(c, rgb(c).map(|channel| channel * shade))
            })
        }
    }
}

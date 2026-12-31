use super::{
    native_object_builds::BuildEffect, native_transitions, trim_canvas, NativeLayerBounds,
    NativeLayerFrame, NativeLayeredFrame,
};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

/// Animate the complete object plane, including its stroke, shadow and media.
pub(super) fn apply(
    layer: &mut NativeLayerFrame,
    effects: &[BuildEffect],
    beneath: &[NativeLayerFrame],
    width: usize,
    height: usize,
    text_effect_rendered: bool,
) {
    let is_raster_effect = |effect: &&BuildEffect| {
        !text_effect_rendered
            || !matches!(
                effect.transition.kind,
                native_transitions::TransitionKind::TextReveal(_)
            )
    };
    if !effects.iter().any(|effect| is_raster_effect(&effect)) {
        return;
    }
    let backdrop = layer.replace.then(|| {
        NativeLayeredFrame {
            width,
            height,
            layers: beneath.to_vec(),
            dynamic_media: false,
        }
        .flatten()
        .pixels
    });
    let bounds = match &backdrop {
        Some(backdrop) => difference_bounds(backdrop, layer.pixels.as_slice(), width, height),
        None => layer.bounds,
    };
    let Some(bounds) = bounds else {
        return;
    };
    let (baseline, mut object) = match &backdrop {
        Some(backdrop) => (
            crop(backdrop, width, bounds),
            crop(layer.pixels.as_slice(), width, bounds),
        ),
        None => (vec![0; layer.pixels.len()], layer.pixels.as_ref().clone()),
    };
    let mut hasher = std::hash::DefaultHasher::new();
    layer.visual_key.hash(&mut hasher);
    for effect in effects.iter().filter(is_raster_effect) {
        format!("{:?}", effect.transition).hash(&mut hasher);
        effect.progress.to_bits().hash(&mut hasher);
        effect.outgoing.hash(&mut hasher);
        let (from, to) = if effect.outgoing {
            (&object, &baseline)
        } else {
            (&baseline, &object)
        };
        let mut output = vec![0; object.len()];
        native_transitions::blend_object(
            &effect.transition,
            effect.progress as f64,
            from,
            to,
            &mut output,
            bounds.width,
            bounds.height,
        );
        object = output;
    }
    if let Some(mut pixels) = backdrop {
        for row in 0..bounds.height {
            let target = ((bounds.y + row) * width + bounds.x) * 4;
            let source = row * bounds.width * 4;
            pixels[target..target + bounds.width * 4]
                .copy_from_slice(&object[source..source + bounds.width * 4]);
        }
        layer.pixels = Arc::new(pixels);
    } else {
        let (pixels, visible) = trim_canvas(object, bounds.width, bounds.height, false);
        layer.pixels = pixels;
        layer.bounds = visible.map(|visible| NativeLayerBounds {
            x: bounds.x + visible.x,
            y: bounds.y + visible.y,
            ..visible
        });
    }
    layer.visual_key = hasher.finish();
    layer.dynamic_media = true;
}

/// Animates the layers from `first` as one object plane.
pub(super) fn apply_group(
    layers: &mut Vec<NativeLayerFrame>,
    first: usize,
    effects: &[BuildEffect],
    width: usize,
    height: usize,
) {
    let members = layers.split_off(first);
    let Some(id) = members.first().map(|layer| layer.id.clone()) else {
        return;
    };
    let mut hasher = std::hash::DefaultHasher::new();
    for member in &members {
        member.visual_key.hash(&mut hasher);
    }
    let replace = members.iter().any(|layer| layer.replace);
    let mut source = if replace { layers.clone() } else { Vec::new() };
    source.extend(members);
    let frame = NativeLayeredFrame {
        width,
        height,
        layers: source,
        dynamic_media: true,
    }
    .flatten();
    let (pixels, bounds) = trim_canvas(frame.pixels, width, height, replace);
    let mut layer = NativeLayerFrame {
        id,
        visual_key: hasher.finish(),
        pixels,
        bounds,
        dynamic_media: true,
        replace,
    };
    apply(&mut layer, effects, layers, width, height, false);
    layers.push(layer);
}

pub(super) fn crop(pixels: &[u8], width: usize, bounds: NativeLayerBounds) -> Vec<u8> {
    let mut cropped = Vec::with_capacity(bounds.width * bounds.height * 4);
    for row in bounds.y..bounds.y + bounds.height {
        let offset = (row * width + bounds.x) * 4;
        cropped.extend_from_slice(&pixels[offset..offset + bounds.width * 4]);
    }
    cropped
}

fn difference_bounds(
    from: &[u8],
    to: &[u8],
    width: usize,
    height: usize,
) -> Option<NativeLayerBounds> {
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for y in 0..height {
        for x in 0..width {
            let offset = (y * width + x) * 4;
            if from[offset..offset + 4] != to[offset..offset + 4] {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
    }
    (right > left && bottom > top).then_some(NativeLayerBounds {
        x: left,
        y: top,
        width: right.saturating_sub(left),
        height: bottom.saturating_sub(top),
    })
}

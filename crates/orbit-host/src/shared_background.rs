//! Moving backgrounds with effects, computed once for all outputs that show them.
//!
//! Effects run on the source picture, before it is placed, so their result does not depend on the
//! output. Displays and NDI render on separate threads; whichever needs a new picture first computes
//! it and the others use that one.

use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use image::DynamicImage;
use serde_json::Value;

use crate::native_compositor::{ColorAdjustment, LiveLayer};
use crate::native_media_effects::ResolvedEffect;

/// Outputs that show the same picture agree on all of this.
#[derive(Clone, Copy)]
pub(crate) struct Background<'a> {
    pub source: [&'a Value; 2],
    /// The size of the picture. Outputs of different sizes can use different reductions of one photo.
    pub size: (u32, u32),
    /// The video frame, which only outputs on one thread have in common.
    pub picture: Option<&'a Arc<DynamicImage>>,
    /// How old a picture may be that another output made.
    pub max_age: Duration,
    pub effects: &'a [ResolvedEffect],
    pub colors: ColorAdjustment,
}

struct Shared<T> {
    source: [Value; 2],
    size: (u32, u32),
    picture: Option<Weak<DynamicImage>>,
    effects: Vec<ResolvedEffect>,
    colors: ColorAdjustment,
    last_used: Instant,
    latest: Arc<Mutex<Latest<T>>>,
}

struct Latest<T> {
    picture: Option<(T, Instant)>,
    /// The outputs that have shown this picture and need a newer one next.
    shown: Vec<String>,
}

pub(crate) struct Backgrounds<T>(Mutex<Vec<Shared<T>>>);

/// Pictures with their effects, before they are placed.
pub(crate) static PICTURES: Backgrounds<Arc<DynamicImage>> = Backgrounds(Mutex::new(Vec::new()));
/// Live backgrounds as they cover an output of one size.
pub(crate) static LAYERS: Backgrounds<LiveLayer> = Backgrounds(Mutex::new(Vec::new()));

/// An older picture is left from before a pause.
pub(crate) const MAX_AGE: Duration = Duration::from_millis(100);
const UNUSED: Duration = Duration::from_secs(1);
/// Slides can hold several objects with effects.
const CAPACITY: usize = 16;

impl<T: Clone> Backgrounds<T> {
    /// The newest picture that `output` has not shown yet, or the result of `compute`.
    pub(crate) fn picture(
        &self,
        background: Background<'_>,
        output: &str,
        compute: impl FnOnce() -> Option<T>,
    ) -> Option<T> {
        let latest = self.latest(background);
        // Another output that needs a new picture waits here instead of computing the same one.
        let mut latest = latest.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((picture, made)) = &latest.picture {
            let still = background.picture.is_some()
                && !background.effects.iter().any(ResolvedEffect::animates);
            if still {
                return Some(picture.clone());
            }
            if made.elapsed() < background.max_age
                && !latest.shown.iter().any(|shown| shown == output)
            {
                let picture = picture.clone();
                latest.shown.push(output.to_owned());
                return Some(picture);
            }
        }
        let picture = compute()?;
        latest.picture = Some((picture.clone(), Instant::now()));
        latest.shown = vec![output.to_owned()];
        Some(picture)
    }

    fn latest(&self, background: Background<'_>) -> Arc<Mutex<Latest<T>>> {
        let now = Instant::now();
        let mut backgrounds = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // Every video frame is another picture; the results of past frames are of no use.
        backgrounds.retain(|shared| {
            shared
                .picture
                .as_ref()
                .is_none_or(|picture| picture.strong_count() > 0)
        });
        let picture = background.picture.map(Arc::downgrade);
        let index = backgrounds.iter().position(|shared| {
            shared.source.each_ref() == background.source
                && shared.size == background.size
                && match (&shared.picture, &picture) {
                    (Some(shared), Some(picture)) => shared.ptr_eq(picture),
                    (None, None) => true,
                    _ => false,
                }
                && shared.effects == background.effects
                && shared.colors == background.colors
        });
        let mut shared = match index {
            Some(index) => backgrounds.remove(index),
            None => Shared {
                source: background.source.map(Value::clone),
                size: background.size,
                picture,
                effects: background.effects.to_vec(),
                colors: background.colors,
                last_used: now,
                latest: Arc::new(Mutex::new(Latest {
                    picture: None,
                    shown: Vec::new(),
                })),
            },
        };
        shared.last_used = now;
        let latest = Arc::clone(&shared.latest);
        backgrounds.insert(0, shared);
        backgrounds.truncate(CAPACITY);
        latest
    }

    fn release_unused(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|shared| shared.last_used.elapsed() < UNUSED);
    }
}

/// Frees the pictures of backgrounds that left every output.
pub(crate) fn release_unused() {
    PICTURES.release_unused();
    LAYERS.release_unused();
    crate::native_media_effects::gpu::release_unused();
}

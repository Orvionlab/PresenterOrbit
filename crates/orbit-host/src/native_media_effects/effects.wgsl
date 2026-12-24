// The media effects of native_media_effects.rs on the graphics card. Both versions must give the same
// picture: the processor computes the effects where no graphics adapter is available.

struct Step {
    // Width, height, effect kind and reduction factor.
    info: vec4f,
    // Width and height of the reduced picture, and the blur direction.
    reduced: vec4f,
    values: array<vec4f, 6>,
    moment: array<vec4f, 8>,
    weights: array<vec4f, 6>,
}

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var blurred: texture_2d<f32>;
@group(0) @binding(3) var linear: sampler;
@group(0) @binding(4) var result: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var<storage, read_write> bytes: array<u32>;

const PI = 3.14159265358979;
const TAU = 6.28318530717959;

fn n(index: u32) -> f32 { return step.values[index].x; }
fn color(index: u32) -> vec3f { return step.values[index].rgb; }
fn size() -> vec2f { return step.info.xy; }

fn load(p: vec2i) -> vec4f {
    return textureLoad(source, clamp(p, vec2i(0), vec2i(size()) - 1), 0);
}
fn sample(p: vec2f) -> vec4f {
    return textureSampleLevel(source, linear, p / size(), 0.0);
}
fn sample_inside(p: vec2f) -> vec4f {
    if any(p < vec2f(0.0)) || any(p > size()) { return vec4f(0.0); }
    return sample(p);
}
fn luminance(c: vec3f) -> f32 { return dot(c, vec3f(0.2126, 0.7152, 0.0722)); }
fn screen(base: vec3f, light: vec3f) -> vec3f { return 1.0 - (1.0 - base) * (1.0 - light); }
fn saturate_by(c: vec3f, amount: f32) -> vec3f {
    let gray = vec3f(luminance(c));
    return clamp(gray + (c - gray) * amount, vec3f(0.0), vec3f(1.0));
}
fn sepia(c: vec3f) -> vec3f {
    return min(vec3f(dot(c, vec3f(0.393, 0.769, 0.189)), dot(c, vec3f(0.349, 0.686, 0.168)),
        dot(c, vec3f(0.272, 0.534, 0.131))), vec3f(1.0));
}
fn hue_rotate(c: vec3f, radians: f32) -> vec3f {
    let s = sin(radians);
    let o = cos(radians);
    return clamp(vec3f(
        dot(c, vec3f(0.213 + o * 0.787 - s * 0.213, 0.715 - o * 0.715 - s * 0.715, 0.072 - o * 0.072 + s * 0.928)),
        dot(c, vec3f(0.213 - o * 0.213 + s * 0.143, 0.715 + o * 0.285 + s * 0.140, 0.072 - o * 0.072 - s * 0.283)),
        dot(c, vec3f(0.213 - o * 0.213 - s * 0.787, 0.715 - o * 0.715 + s * 0.715, 0.072 + o * 0.928 + s * 0.072)),
    ), vec3f(0.0), vec3f(1.0));
}
// `smoothstep` is undefined for equal edges.
fn ramp(low: f32, high: f32, x: f32) -> f32 {
    let t = clamp((x - low) / max(high - low, 1e-6), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}
// The number of whole cells before a place. Division on a graphics card can end just below a whole number.
fn cells_before(place: vec2f, cell: f32) -> vec2f { return floor(place / cell + 1e-4); }
fn wrap(value: f32, period: f32) -> f32 { return value - floor(value / period) * period; }
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    var h = (bitcast<u32>(x) * 0x8da6b343u) ^ (bitcast<u32>(y) * 0xd8163841u) ^ (seed * 0xcb1ab31fu);
    h ^= h >> 16u;
    h *= 0x7feb352du;
    h ^= h >> 15u;
    h *= 0x846ca68bu;
    h ^= h >> 16u;
    return f32(h) / 4294967296.0;
}
fn noise(p: vec2f, seed: u32) -> f32 {
    let cell = vec2i(floor(p));
    let part = p - floor(p);
    let t = part * part * (3.0 - 2.0 * part);
    let top = mix(hash(cell.x, cell.y, seed), hash(cell.x + 1, cell.y, seed), t.x);
    let bottom = mix(hash(cell.x, cell.y + 1, seed), hash(cell.x + 1, cell.y + 1, seed), t.x);
    return mix(top, bottom, t.y);
}
fn gradient(p: vec2i) -> vec2f {
    let a = luminance(load(p + vec2i(-1, -1)).rgb);
    let b = luminance(load(p + vec2i(0, -1)).rgb);
    let c = luminance(load(p + vec2i(1, -1)).rgb);
    let d = luminance(load(p + vec2i(-1, 0)).rgb);
    let e = luminance(load(p + vec2i(1, 0)).rgb);
    let f = luminance(load(p + vec2i(-1, 1)).rgb);
    let g = luminance(load(p + vec2i(0, 1)).rgb);
    let h = luminance(load(p + vec2i(1, 1)).rgb);
    return vec2f(c + 2.0 * e + h - a - 2.0 * d - f, f + 2.0 * g + h - a - 2.0 * b - c);
}
fn blur_at(p: vec2f) -> vec4f {
    let place = clamp(p / step.info.w, vec2f(0.5), step.reduced.xy - 0.5);
    let c = textureSampleLevel(blurred, linear, place / vec2f(textureDimensions(blurred)), 0.0);
    return vec4f(c.rgb / max(c.a, 1e-6), c.a);
}
fn coverage(p: vec2f, ink: f32, degrees: f32, cell: f32, softness: f32) -> f32 {
    let s = sin(radians(degrees));
    let c = cos(radians(degrees));
    let turned = vec2f(p.x * c + p.y * s, -p.x * s + p.y * c) / cell;
    let distance = length(turned - floor(turned) - 0.5) * cell;
    let radius = sqrt(ink) * cell * 0.7;
    return 1.0 - ramp(radius - softness, radius + softness, distance);
}
fn heat(position: f32) -> vec3f {
    var stops = array<vec3f, 6>(vec3f(0.0), vec3f(0.1, 0.0, 0.6), vec3f(0.7, 0.0, 0.7),
        vec3f(1.0, 0.1, 0.0), vec3f(1.0, 0.9, 0.0), vec3f(1.0));
    let index = min(u32(position), 4u);
    return mix(stops[index], stops[index + 1u], position - f32(index));
}

// The cases follow the order of `EffectKind`.
fn shade(at: vec2i) -> vec4f {
    let p = vec2f(at) + 0.5;
    let c = load(at);
    let extent = size();
    let side = max(extent.x, extent.y);
    let scale = side / 1920.0;
    let center = extent / 2.0;
    let half_diagonal = max(length(center), 1.0);
    let from_center = p - center;
    let distance = length(from_center) / half_diagonal;
    let now = step.moment[0];
    switch u32(step.info.z) {
        case 0u: { // AlphaAdjust
            return vec4f(c.rgb, c.a * n(0u));
        }
        case 1u: { // AdjustColor
            let toned = saturate_by(hue_rotate(c.rgb, n(0u)), n(1u));
            return vec4f((clamp(toned + n(2u), vec3f(0.0), vec3f(1.0)) - 0.5) * n(3u) + 0.5, c.a);
        }
        case 2u: { // RgbAdjust
            return c * vec4f(n(0u), n(1u), n(2u), 1.0);
        }
        case 3u: { // Blur
            return blur_at(p);
        }
        case 4u: { // CrtMonitor
            let cell = max(n(1u) * scale * 2.0, 1.0);
            let scan = 0.65 + 0.35 * sin(PI * wrap(f32(at.y), cell) / cell);
            var mask = vec3f(0.75);
            mask[u32(cells_before(vec2f(at), cell / 3.0).x) % 3u] = 1.0;
            return vec4f(min(c.rgb * mask * scan * n(0u), vec3f(1.0)), c.a);
        }
        case 5u: { // ColorBlobs
            var light = vec3f(0.0);
            for (var i = 0u; i < 4u; i++) {
                let d = p / extent - step.moment[i].xy;
                light = screen(light, step.moment[i + 4u].rgb * exp(-dot(d, d) / 0.06));
            }
            return vec4f(mix(c.rgb, screen(c.rgb, light), n(0u)), c.a);
        }
        case 6u: { // ColorFilter
            return vec4f(c.rgb * color(0u), c.a);
        }
        case 7u: { // ColorInvert
            return vec4f(1.0 - c.rgb, c.a);
        }
        case 8u: { // ColorKey
            let away = length(c.rgb - color(0u)) / sqrt(3.0);
            return vec4f(c.rgb, c.a * ramp(n(1u) * 0.5, n(1u), away));
        }
        case 9u: { // ColorPosterize
            let levels = max(n(0u), 1.0);
            let curved = pow(max(c.rgb, vec3f(0.0)), vec3f(n(1u)));
            // As in `cells_before`.
            let level = min(floor(curved * levels + 1e-4), vec3f(levels - 1.0));
            return vec4f(pow(level / max(levels - 1.0, 1.0), vec3f(1.0 / n(1u))), c.a);
        }
        case 10u: { // ColorSwap
            let away = length(c.rgb - color(1u)) / sqrt(3.0);
            let weight = 1.0 - ramp(n(0u) * 0.5, n(0u), away);
            return vec4f(clamp(c.rgb + (color(2u) - color(1u)) * weight, vec3f(0.0), vec3f(1.0)), c.a);
        }
        case 11u: { // Dots
            let cell = max((6.0 + 18.0 * n(0u)) * scale, 2.0);
            let middle = (cells_before(p, cell) + 0.5) * cell;
            let dot_color = sample(min(middle, extent - 0.5));
            let light = luminance(dot_color.rgb);
            let radius = cell * 0.5 * sqrt(light) * 1.15;
            let inside = 1.0 - ramp(radius - 0.75, radius + 0.75, length(p - middle));
            return vec4f(mix(vec3f(light), dot_color.rgb, n(1u)) * inside, dot_color.a);
        }
        case 12u: { // EdgeBlur
            let inner = 1.0 - n(1u);
            return mix(c, blur_at(p), ramp(inner - 0.25, inner + 0.25, distance));
        }
        case 13u: { // EdgeOutline
            let edge = min(length(gradient(at)) * 2.0, 1.0);
            let base = mix(vec3f(luminance(c.rgb)), c.rgb, n(1u));
            return vec4f(max(base * (1.0 - edge * (0.5 + n(0u))), vec3f(0.0)), c.a);
        }
        case 14u: { // Emboss
            let light = vec2f(n(0u), n(1u)) * 2.0 - 1.0;
            return vec4f(vec3f(clamp(0.5 + dot(gradient(at), light) * 0.5, 0.0, 1.0)), c.a);
        }
        case 15u: { // GrayInvert
            return vec4f(vec3f(1.0 - luminance(c.rgb)), c.a);
        }
        case 16u: { // Halftone
            let cell = max(8.0 * scale, 3.0);
            let softness = (1.0 - n(0u)) * cell * 0.3 + 0.5;
            let inks = 1.0 - c.rgb;
            let black = min(min(min(inks.r, inks.g), inks.b) * n(1u), 1.0);
            let rest = max(inks - black * n(2u), vec3f(0.0));
            let k = 1.0 - coverage(p, black, 45.0, cell, softness);
            return vec4f(vec3f(
                1.0 - coverage(p, rest.r, 15.0, cell, softness),
                1.0 - coverage(p, rest.g, 75.0, cell, softness),
                1.0 - coverage(p, rest.b, 0.0, cell, softness),
            ) * k, c.a);
        }
        case 17u: { // HeatSignature
            return vec4f(heat(clamp(luminance(c.rgb), 0.0, 1.0) * 5.0), c.a);
        }
        case 18u: { // Hexagon
            // Pointy-top axial coordinates, rounded to the nearest hexagon.
            let cell = max(n(0u) * scale, 2.0) / 2.0;
            let q = (sqrt(3.0) / 3.0 * p.x - p.y / 3.0) / cell;
            let r = (2.0 / 3.0 * p.y) / cell;
            var rounded = round(vec3f(q, r, -q - r));
            let off = abs(rounded - vec3f(q, r, -q - r));
            if off.x > off.y && off.x > off.z {
                rounded.x = -rounded.y - rounded.z;
            } else if off.y > off.z {
                rounded.y = -rounded.x - rounded.z;
            }
            let middle = vec2f(cell * sqrt(3.0) * (rounded.x + rounded.y / 2.0), cell * 1.5 * rounded.y);
            return sample(clamp(middle, vec2f(0.5), extent - 0.5));
        }
        case 19u: { // ImageDistortion
            let radius = min(center.x, center.y);
            let away = length(from_center) / radius;
            if away >= 1.0 || away == 0.0 { return c; }
            return sample(center + from_center * pow(away, n(0u)) / away);
        }
        case 20u, 21u: { // Kaleidoscope1, Kaleidoscope2
            let segment = TAU / max(n(1u), 2.0);
            let middle = center + vec2f(n(2u), n(3u)) * center;
            let d = p - middle;
            var radius = length(d);
            var angle = wrap(atan2(d.y, d.x) + now.x, segment);
            if angle > segment / 2.0 { angle = segment - angle; }
            if u32(step.info.z) == 21u {
                // Mirror the distance too, so the pattern repeats in rings.
                let period = side * 0.25;
                let phase = wrap(radius / period, 2.0);
                radius = select(phase, 2.0 - phase, phase > 1.0) * period;
                angle -= now.x * 2.0;
            }
            // Mirror-repeat outside the picture.
            let place = middle + vec2f(cos(angle), sin(angle)) * radius;
            let folded = place - floor(place / (extent * 2.0)) * extent * 2.0;
            return sample(select(folded, extent * 2.0 - folded, folded > extent));
        }
        case 22u: { // LensDistortion
            let strength = 0.25 * n(0u);
            let spread = 0.06 * n(1u) * 4.0;
            let r2 = distance * distance;
            let k = strength * vec3f(1.0 - spread, 1.0, 1.0 + spread);
            let factor = (1.0 + k * 0.5) / (1.0 + k * r2);
            let green = sample_inside(center + from_center * factor.y);
            return vec4f(sample_inside(center + from_center * factor.x).r, green.g,
                sample_inside(center + from_center * factor.z).b, green.a);
        }
        case 23u: { // OldFilm
            let film = sample(p + vec2f(0.0, now.x));
            let grain = (hash(at.x, at.y, u32(now.z)) - 0.5) * n(1u) * 0.35;
            let vignette = (1.0 - n(3u)) * 0.8;
            let shadow = 1.0 - ramp(vignette, vignette + 0.6, distance) * 0.8;
            var toned = clamp((mix(film.rgb, sepia(film.rgb), n(0u)) + grain) * now.y * shadow,
                vec3f(0.0), vec3f(1.0));
            let near = 0.75 * max(scale, 1.0);
            if any(abs(p.x - step.moment[1]) < vec4f(near)) || any(abs(p.x - step.moment[2]) < vec4f(near)) {
                toned = mix(toned, vec3f(0.9), 0.6);
            }
            return vec4f(toned, film.a);
        }
        case 24u: { // Picasso
            let place = p * 8.0 / side;
            let offset = vec2f(noise(place + vec2f(now.x, 0.0), 11u), noise(place + vec2f(0.0, now.x), 13u));
            let paint = sample(p + (offset - 0.5) * 2.0 * 0.006 * side);
            return vec4f(floor(saturate_by(paint.rgb, 1.3) * 6.0 + 0.5) / 6.0, paint.a);
        }
        case 25u: { // Pixelize
            let block = max(n(0u) * 0.06 * side, 1.0);
            return sample(min((cells_before(vec2f(at), block) + 0.5) * block, extent - 0.5));
        }
        case 26u: { // Plasma
            let place = p / side * 8.0;
            let value = sin(place.x + now.x) + sin(place.y * 1.3 - now.y)
                + sin((place.x + place.y) * 0.7 + now.y) + sin(length(place) * 0.9 - now.x);
            let phase = value * PI / 2.0;
            let plasma = sin(vec3f(phase, phase + TAU / 3.0, phase + 2.0 * TAU / 3.0)) * 0.5 + 0.5;
            return vec4f(mix(c.rgb, screen(c.rgb, plasma), n(0u)), c.a);
        }
        case 27u: { // RadialBlur
            let iterations = u32(max(round(n(2u)), 1.0));
            var sum = c;
            var total = 1.0;
            var weight = 1.0;
            for (var i = 1u; i < iterations; i++) {
                weight *= n(3u);
                sum += sample(mix(p, now.xy, f32(i) / f32(iterations) * 0.15)) * weight;
                total += weight;
            }
            return mix(c, sum / total, n(0u));
        }
        case 28u: { // RippleCenter
            let radius = max(length(from_center), 1e-3);
            return sample(p + from_center / radius * sin(radius / side * 80.0 - now.x) * 0.004 * side);
        }
        case 29u: { // RippleSide
            return sample(p + vec2f(sin(p.y / side * 40.0 + now.x) * 0.006 * side, 0.0));
        }
        case 30u: { // Sepia
            return vec4f(sepia(c.rgb), c.a);
        }
        case 31u: { // Shake
            return sample(p + now.xy);
        }
        case 32u: { // Stars
            let d = from_center / side;
            let radius = max(length(d), 1e-4);
            let cell_angle = i32(floor(atan2(d.y, d.x) / TAU * 90.0));
            var light = 0.0;
            for (var layer = 0u; layer < 3u; layer++) {
                let depth = now[layer];
                let ring = radius / (depth * depth + 0.02) * 0.4 * 6.0;
                if hash(cell_angle, i32(floor(ring)), layer + 23u) > 0.94 {
                    let fade = ramp(0.0, 0.3, depth) * (1.0 - ramp(0.85, 1.0, depth));
                    light = max(light, pow(1.0 - abs(fract(ring) - 0.5) * 2.0, 6.0) * fade);
                }
            }
            return vec4f(min(c.rgb + light * n(1u), vec3f(1.0)), c.a);
        }
        case 33u: { // Strobe
            return vec4f(mix(c.rgb, color(4u), n(2u) * now.x), c.a);
        }
        case 34u: { // Tile
            let cells = max(n(0u), 1.0);
            let grid = n(1u) * scale;
            let cell = extent / cells;
            let local = p - floor(p / cell) * cell;
            if grid > 0.0 && (any(local < vec2f(grid / 2.0)) || any(cell - local < vec2f(grid / 2.0))) {
                return vec4f(0.0, 0.0, 0.0, 1.0);
            }
            return sample(local * cells);
        }
        case 35u: { // Toon
            let levels = max(n(0u), 1.0);
            let edge = ramp(0.35, 0.6, length(gradient(at)));
            let toned = floor(saturate_by(c.rgb, 1.0 + n(1u)) * levels + 0.5) / levels;
            return vec4f(min(toned, vec3f(1.0)) * (1.0 - edge), c.a);
        }
        case 36u: { // TwoColor
            return vec4f(mix(color(0u), color(1u), clamp(luminance(c.rgb), 0.0, 1.0)), c.a);
        }
        case 37u: { // Vignette
            let inner = n(0u) / 100.0;
            return vec4f(c.rgb * (1.0 - ramp(inner, inner + 0.5, distance)), c.a);
        }
        default: { return c; }
    }
}

@compute @workgroup_size(8, 8)
fn effect(@builtin(global_invocation_id) id: vec3u) {
    if any(vec2f(id.xy) >= size()) { return; }
    textureStore(result, id.xy, clamp(shade(vec2i(id.xy)), vec4f(0.0), vec4f(1.0)));
}

// Averages blocks of pixels with premultiplied colors.
@compute @workgroup_size(8, 8)
fn reduce(@builtin(global_invocation_id) id: vec3u) {
    if any(vec2f(id.xy) >= step.reduced.xy) { return; }
    let factor = u32(step.info.w);
    let first = id.xy * factor;
    let last = min(first + factor, vec2u(size()));
    var sum = vec4f(0.0);
    for (var y = first.y; y < last.y; y++) {
        for (var x = first.x; x < last.x; x++) {
            let c = textureLoad(source, vec2u(x, y), 0);
            sum += vec4f(c.rgb * c.a, c.a);
        }
    }
    let count = (last - first).x * (last - first).y;
    textureStore(result, id.xy, sum / f32(count));
}

@compute @workgroup_size(8, 8)
fn blur(@builtin(global_invocation_id) id: vec3u) {
    if any(vec2f(id.xy) >= step.reduced.xy) { return; }
    let direction = vec2i(step.reduced.zw);
    let end = vec2i(step.reduced.xy);
    var sum = vec4f(0.0);
    var total = 0.0;
    for (var i = -23; i <= 23; i++) {
        let at = vec2i(id.xy) + direction * i;
        let weight = step.weights[abs(i) / 4][abs(i) % 4];
        if weight == 0.0 || any(at < vec2i(0)) || any(at >= end) { continue; }
        sum += textureLoad(source, at, 0) * weight;
        total += weight;
    }
    textureStore(result, id.xy, sum / total);
}

@compute @workgroup_size(8, 8)
fn pack(@builtin(global_invocation_id) id: vec3u) {
    if any(vec2f(id.xy) >= size()) { return; }
    bytes[id.y * u32(step.info.x) + id.x] = pack4x8unorm(textureLoad(source, id.xy, 0));
}

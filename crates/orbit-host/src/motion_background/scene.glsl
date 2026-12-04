#version 450
// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted for Presenter Orbit's native WGPU renderer on 2026-12-04. See PEEK-NOTICES.txt.

layout(location = 0) out vec4 outColor;
layout(std140, set = 0, binding = 0) uniform Scene {
    vec4 background;
    vec4 color0;
    vec4 color1;
    vec4 color2;
    vec4 color3;
    vec2 resolution;
    float phase;
    float frame;
    float scale;
    float detail;
    float warp;
    float motion;
    float cycles;
    float intensity;
    float softness;
    float shape;
    float textureAmount;
    float angle;
    float seed;
    float finishAmount;
    float finishSize;
    float grain;
    float vignette;
    float contrast;
    float saturation;
    float brightness;
    float space;
    float spaceSize;
    ivec4 modes;
    vec4 optics;
} params;

#define uBg params.background.rgb
#define uC0 params.color0.rgb
#define uC1 params.color1.rgb
#define uC2 params.color2.rgb
#define uC3 params.color3.rgb
#define uRes params.resolution
#define uPhase params.phase
#define uFrame params.frame
#define uScale params.scale
#define uDetail params.detail
#define uWarp params.warp
#define uMotion params.motion
#define uCycles params.cycles
#define uIntensity params.intensity
#define uSoftness params.softness
#define uP1 params.shape
#define uP2 params.textureAmount
#define uAngle params.angle
#define uSeed params.seed
#define uFinishAmt params.finishAmount
#define uFinishSize params.finishSize
#define uGrain params.grain
#define uVignette params.vignette
#define uContrast params.contrast
#define uSaturation params.saturation
#define uBrightness params.brightness
#define uSpace params.space
#define uSpaceSize params.spaceSize
#define uLook params.modes.x
#define uFinish params.modes.y
#define uRaw params.modes.z

float postHash(vec2 p){ vec3 p3 = fract(vec3(p.xyx) * 0.1031); p3 += dot(p3, p3.yzx + 33.33); return fract((p3.x + p3.y) * p3.z); }
vec3 postProcess(vec3 col, vec2 frag, vec2 p){
  // Space: let the image fall away to the background around a soft centre.
  if (uSpace > 0.0){
    float dd = length(p * vec2(0.62, 1.0));
    float m = smoothstep(mix(0.05, 0.45, uSpaceSize), mix(0.45, 1.0, uSpaceSize), dd);
    col = mix(col, uBg, uSpace * m);
  }
  col *= uBrightness;
  float l = dot(col, vec3(0.2126, 0.7152, 0.0722));
  col = mix(vec3(l), col, uSaturation);
  col = (col - 0.5) * uContrast + 0.5;
  float vig = (1.0 - smoothstep(0.25, 1.25, length(p * vec2(0.85, 1.0))));
  col *= mix(1.0, vig, uVignette);
  float g = postHash(frag + mod(uFrame, 997.0) * 17.31) - 0.5;
  col += g * uGrain * 0.18;
  col += (postHash(frag * 1.37 + 9.1 + uFrame) - 0.5) / 255.0;   // de-banding dither
  return clamp(col, 0.0, 1.0);
}

#if LENS_COMPOSITE
layout(set = 0, binding = 1) uniform texture2D sceneTexture;
layout(set = 0, binding = 2) uniform texture2D reducedTexture;
layout(set = 0, binding = 3) uniform sampler lensSampler;

vec3 reduced(vec2 uv) { return texture(sampler2D(reducedTexture, lensSampler), uv).rgb; }
vec3 lensTint(vec3 color) {
  float luma = dot(color, vec3(0.2126, 0.7152, 0.0722));
  return max(mix(vec3(luma), color, 1.7), 0.0);
}
void main() {
  vec2 frag = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);
  vec2 uv = gl_FragCoord.xy / uRes;
  vec3 color = texture(sampler2D(sceneTexture, lensSampler), uv).rgb;
  vec2 stepSize = vec2(uRes.y / uRes.x, 1.0);
  if (params.optics.x > 0.0) {
    vec2 offset = stepSize * params.optics.x * 0.065;
    vec3 soft = 0.4 * reduced(uv) + 0.15 * (
      reduced(uv + vec2(offset.x, 0.0)) + reduced(uv - vec2(offset.x, 0.0)) +
      reduced(uv + vec2(0.0, offset.y)) + reduced(uv - vec2(0.0, offset.y)));
    color = mix(color, soft, min(params.optics.x * 5.0, 1.0));
  }
  if (params.optics.y > 0.0) {
    vec2 offset = stepSize * (0.008 + params.optics.z * 0.09);
    vec3 halo = 0.24 * reduced(uv) + 0.19 * (
      reduced(uv + vec2(offset.x, 0.0)) + reduced(uv - vec2(offset.x, 0.0)) +
      reduced(uv + vec2(0.0, offset.y)) + reduced(uv - vec2(0.0, offset.y)));
    color += lensTint(halo) * params.optics.y * 1.4;
  }
  if (params.optics.w > 0.0) {
    vec2 offset = vec2(stepSize.x * 0.065, 0.0);
    vec3 streak = reduced(uv) * 0.24
      + 0.24 * (reduced(uv + offset) + reduced(uv - offset))
      + 0.14 * (reduced(uv + offset * 2.0) + reduced(uv - offset * 2.0));
    color += lensTint(max(streak - 0.3, 0.0)) * params.optics.w * 2.5;
  }
  vec3 shoulder = 0.75 + 0.25 * (1.0 - exp(-max(color - 0.75, 0.0) / 0.25));
  color = mix(color, shoulder, step(0.75, color));
  outColor = vec4(postProcess(color, frag, (frag - 0.5 * uRes) / uRes.y), 1.0);
}
#else
#define TAU 6.28318530718

// ---------------------------------------------------------------------------
// 3D simplex noise (Ashima Arts / Stefan Gustavson, MIT licence)
vec3 mod289(vec3 x){ return x - floor(x * (1.0/289.0)) * 289.0; }
vec4 mod289(vec4 x){ return x - floor(x * (1.0/289.0)) * 289.0; }
vec4 permute(vec4 x){ return mod289(((x*34.0)+10.0)*x); }
vec4 taylorInvSqrt(vec4 r){ return 1.79284291400159 - 0.85373472095314 * r; }
float snoise(vec3 v){
  const vec2 C = vec2(1.0/6.0, 1.0/3.0);
  const vec4 D = vec4(0.0, 0.5, 1.0, 2.0);
  vec3 i  = floor(v + dot(v, C.yyy));
  vec3 x0 = v - i + dot(i, C.xxx);
  vec3 g  = step(x0.yzx, x0.xyz);
  vec3 l  = 1.0 - g;
  vec3 i1 = min(g.xyz, l.zxy);
  vec3 i2 = max(g.xyz, l.zxy);
  vec3 x1 = x0 - i1 + C.xxx;
  vec3 x2 = x0 - i2 + C.yyy;
  vec3 x3 = x0 - D.yyy;
  i = mod289(i);
  vec4 p = permute(permute(permute(
            i.z + vec4(0.0, i1.z, i2.z, 1.0))
          + i.y + vec4(0.0, i1.y, i2.y, 1.0))
          + i.x + vec4(0.0, i1.x, i2.x, 1.0));
  float n_ = 0.142857142857;
  vec3 ns = n_ * D.wyz - D.xzx;
  vec4 j  = p - 49.0 * floor(p * ns.z * ns.z);
  vec4 x_ = floor(j * ns.z);
  vec4 y_ = floor(j - 7.0 * x_);
  vec4 x  = x_ * ns.x + ns.yyyy;
  vec4 y  = y_ * ns.x + ns.yyyy;
  vec4 h  = 1.0 - abs(x) - abs(y);
  vec4 b0 = vec4(x.xy, y.xy);
  vec4 b1 = vec4(x.zw, y.zw);
  vec4 s0 = floor(b0)*2.0 + 1.0;
  vec4 s1 = floor(b1)*2.0 + 1.0;
  vec4 sh = -step(h, vec4(0.0));
  vec4 a0 = b0.xzyw + s0.xzyw*sh.xxyy;
  vec4 a1 = b1.xzyw + s1.xzyw*sh.zzww;
  vec3 p0 = vec3(a0.xy, h.x);
  vec3 p1 = vec3(a0.zw, h.y);
  vec3 p2 = vec3(a1.xy, h.z);
  vec3 p3 = vec3(a1.zw, h.w);
  vec4 norm = taylorInvSqrt(vec4(dot(p0,p0), dot(p1,p1), dot(p2,p2), dot(p3,p3)));
  p0 *= norm.x; p1 *= norm.y; p2 *= norm.z; p3 *= norm.w;
  vec4 m = max(0.5 - vec4(dot(x0,x0), dot(x1,x1), dot(x2,x2), dot(x3,x3)), 0.0);
  m = m * m;
  return 105.0 * dot(m*m, vec4(dot(p0,x0), dot(p1,x1), dot(p2,x2), dot(p3,x3)));
}
// ---------------------------------------------------------------------------

float hash12(vec2 p){ vec3 p3 = fract(vec3(p.xyx) * 0.1031); p3 += dot(p3, p3.yzx + 33.33); return fract((p3.x + p3.y) * p3.z); }
vec2  hash22(vec2 p){ vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973)); p3 += dot(p3, p3.yzx + 33.33); return fract((p3.xx + p3.yz) * p3.zy); }

float loopAngle(){ return TAU * uPhase * uCycles; }

// Loopable noise: the sample point travels around a circle of radius rad in a
// plane spanned by an (octave-specific) 2D direction and the noise z axis.
float lnoise(vec2 p, float k, float rad){
  float a = loopAngle() + k * 2.399;
  vec2 dir = vec2(cos(k * 1.7 + uSeed), sin(k * 1.7 + uSeed));
  return snoise(vec3(p + dir * cos(a) * rad, sin(a) * rad + uSeed * 3.17 + k * 11.3));
}

float fbm(vec2 p, float rad){
  float s = 0.0, amp = 0.5, n = 0.0;
  mat2 m = mat2(1.6, 1.2, -1.2, 1.6);
  for (int i = 0; i < 7; i++){
    float w = clamp(uDetail - float(i), 0.0, 1.0);
    if (w <= 0.0) break;
    s += amp * w * lnoise(p, float(i), rad * (1.0 + 0.35 * float(i)));
    n += amp * w;
    p = m * p; amp *= 0.5;
  }
  return s / max(n, 1e-3);   // roughly -1..1
}

vec3 ramp(float x){
  x = clamp(x, 0.0, 1.0) * 3.0;
  if (x < 1.0) return mix(uC0, uC1, smoothstep(0.0, 1.0, x));
  if (x < 2.0) return mix(uC1, uC2, smoothstep(0.0, 1.0, x - 1.0));
  return mix(uC2, uC3, smoothstep(0.0, 1.0, x - 2.0));
}

float R(){ return uMotion * 0.6; }

// ---------------------------------------------------------------- looks ----

// 0 Aurora: curtains of light rising from a wavy base line.
vec3 lookAurora(vec2 p){
  vec3 col = uBg;
  for (int k = 0; k < 3; k++){
    float fk = float(k);
    float base = (0.12 - fk * 0.16) + uWarp * 0.35 * fbm(vec2(p.x * 0.7 + fk * 3.1, fk * 1.7), R());
    float d = p.y - base;
    float up = exp(-max(d, 0.0) * mix(6.0, 1.5, uP1));
    float down = exp(-pow(min(d, 0.0) * mix(30.0, 8.0, uSoftness), 2.0));
    float streak = 0.55 + 0.45 * fbm(vec2(p.x * 9.0 * uP2 + fk * 5.0, d * 0.8), R() * 1.2);
    vec3 c = ramp(0.15 + fk * 0.3 + 0.25 * d);
    col += c * up * down * streak * uIntensity * 0.75;
  }
  return col;
}

// 1 Flow: domain-warped noise, glossy silk / liquid chrome.
vec3 lookFlow(vec2 p){
  float r = R();
  vec2 q = vec2(fbm(p, r), fbm(p + vec2(5.2, 1.3), r));
  vec2 s = vec2(fbm(p + uWarp * 2.0 * q + vec2(1.7, 9.2), r),
                fbm(p + uWarp * 2.0 * q + vec2(8.3, 2.8), r));
  float f = fbm(p + uWarp * 2.5 * s, r);
  float bands = 0.5 + 0.5 * sin(f * mix(2.0, 18.0, uP2) + length(q) * 3.0);
  float v = mix(0.5 + 0.5 * f, bands, uP2);
  vec3 col = ramp(clamp(v * 1.05 + 0.2 * length(s) - 0.05, 0.0, 1.0));
  // Specular from the screen-space gradient (normalised to screen height so
  // preview and 4K export match). Softness widens and calms the highlights.
  vec2 g = vec2(dFdx(v), -dFdy(v)) * uRes.y * mix(0.012, 0.004, uSoftness);
  vec3 n = normalize(vec3(-g, 1.0));
  vec3 L = normalize(vec3(-0.4, 0.6, 0.7));
  float spec = pow(max(dot(reflect(-L, n), vec3(0.0, 0.0, 1.0)), 0.0), mix(18.0, 6.0, uSoftness));
  col = col * (0.8 + 0.3 * dot(n, L)) + ramp(1.0) * spec * uP1 * 0.9;
  return mix(uBg, col, clamp(uIntensity, 0.0, 1.5));
}

// 2 Mesh: four soft colour blobs orbiting, gently warped.
vec3 lookMesh(vec2 p){
  float r = R();
  vec2 w = p + uWarp * 0.45 * vec2(fbm(p * 0.8, r), fbm(p * 0.8 + 7.0, r));
  vec3 acc = vec3(0.0); float ws = 0.0;
  for (int i = 0; i < 4; i++){
    float fi = float(i);
    float a = loopAngle() + fi * 1.571;
    vec2 c = vec2(cos(fi * 2.4 + uSeed) * 0.62, sin(fi * 1.7 + uSeed * 1.3) * 0.36)
           + uMotion * 0.28 * vec2(cos(a + fi), sin(2.0 * a + fi * 0.7));
    float d = length(w - c);
    float wt = 1.0 / (pow(d, 1.5 + uP1 * 4.0) + 0.02);
    vec3 cc = i == 0 ? uC0 : i == 1 ? uC1 : i == 2 ? uC2 : uC3;
    acc += cc * wt; ws += wt;
  }
  vec3 col = acc / ws;
  col = mix(col, uBg, uP2 * smoothstep(0.2, 1.2, length(p)));
  return col * uIntensity;
}

// 3 Rays: god rays and a halo ring from a light source.
vec3 lookRays(vec2 p){
  vec2 c = vec2(0.0, mix(-0.2, 0.75, uP2));
  vec2 d = p - c;
  float dist = length(d);
  vec2 dir = d / max(dist, 1e-4);
  float rays = 0.5 + 0.5 * fbm(dir * 2.2 * (0.6 + uWarp) + vec2(0.0, dist * 0.15), R());
  rays = pow(rays, mix(1.0, 4.0, 1.0 - uSoftness));
  float fall = exp(-dist * mix(4.0, 0.8, uIntensity * 0.6));
  float ring = exp(-pow((dist - uP1 * 0.6) * mix(40.0, 8.0, uSoftness), 2.0)) * step(0.02, uP1);
  float core = exp(-dist * 10.0);
  vec3 col = uBg;
  col += ramp(0.3 + 0.5 * dist) * rays * fall * uIntensity;
  col += ramp(0.85) * ring * 0.6 * uIntensity;
  col += ramp(1.0) * core * 0.7 * uIntensity;
  return col;
}

// 4 Lines: many fine glowing lines riding a shared noise wave.
vec3 lookLines(vec2 p){
  vec3 col = uBg;
  float count = floor(mix(6.0, 48.0, uP1));
  float spread = mix(0.1, 0.9, uP2);
  for (int i = 0; i < 48; i++){
    float fi = float(i);
    if (fi >= count) break;
    float t = fi / max(count - 1.0, 1.0);
    float y = (t - 0.5) * spread + uWarp * 0.35 * fbm(vec2(p.x * 0.9 + t * 0.6, t * 0.8), R());
    float dd = abs(p.y - y);
    float w = mix(0.0015, 0.012, uSoftness);
    float line = w / (dd + w) * exp(-dd * 30.0);
    col += ramp(t) * line * uIntensity * 0.9;
  }
  return col;
}

// 5 Bokeh: soft out-of-focus lights drifting upwards.
vec3 lookBokeh(vec2 p){
  vec3 col = mix(uBg, ramp(0.1) * 0.6, 0.5 + 0.5 * fbm(p * 0.6, R() * 0.5));
  for (int layer = 0; layer < 3; layer++){
    float fl = float(layer);
    float cells = mix(3.0, 9.0, uP1) * (1.0 + fl * 0.7);
    vec2 q = p * cells;
    // Seamless rise: the pattern repeats every "period" rows (a little more
    // than the screen height), and each loop moves it exactly one period up.
    float period = ceil(cells) + 1.0;
    q.y -= uPhase * period;
    q.x += sin(loopAngle() + fl * 2.0) * 0.3 * uMotion;
    vec2 id = floor(q), f = fract(q) - 0.5;
    id.y = mod(id.y, period);
    vec2 h = hash22(id + fl * 17.0 + uSeed);
    if (h.x > mix(0.25, 0.95, uWarp)) continue;
    float rad = mix(0.1, 0.36, hash12(id + 3.1 + fl));
    vec2 o = (h - 0.5) * 2.0 * (0.48 - rad);   // keep the disc inside its cell
    float d = length(f - o);
    float edge = mix(0.02, 0.35, uSoftness);
    float disc = (1.0 - smoothstep(rad * (1.0 - edge), rad, d));
    float rim = smoothstep(rad * 0.8, rad * 0.92, d) - smoothstep(rad * 0.92, rad, d);
    float tw = 0.65 + 0.35 * sin(loopAngle() * 2.0 + h.y * TAU);
    col += ramp(h.y) * (disc * 0.55 + rim * 0.25 * uP2) * tw * uIntensity / (1.0 + fl * 0.6);
  }
  return col;
}

// 6 Smoke: layered drifting haze lit from above.
vec3 lookSmoke(vec2 p){
  float r = R();
  float f1 = fbm(p * 0.9, r);
  float f2 = fbm(p * 1.8 + uWarp * 1.5 * vec2(f1, -f1), r * 1.3);
  float dens = smoothstep(-0.4 + uSoftness * 0.3, 0.6, f2 + 0.3 * f1);
  float light = mix(1.0, smoothstep(-0.9, 0.7, p.y), uP2);
  vec3 col = mix(uBg, ramp(0.5 + 0.5 * f2), dens * uIntensity * light);
  col += ramp(1.0) * pow(max(f2, 0.0), 3.0) * uP1 * light;
  return col;
}

// 7 Orb: a soft glowing sphere with a swirling interior.
vec3 lookOrb(vec2 p){
  float r = R();
  float rad = mix(0.15, 0.48, uP1);
  float wob = 1.0 + 0.12 * uWarp * fbm(normalize(p + 1e-4) * 1.5, r);
  float d = length(p) / (rad * wob);
  float inner = fbm(p * 2.5 + 0.4 * vec2(fbm(p * 1.2, r), fbm(p * 1.2 + 3.3, r)), r);
  float body = (1.0 - smoothstep(1.0 - mix(0.03, 0.5, uSoftness), 1.0, d));
  float glow = exp(-max(d - 1.0, 0.0) * mix(6.0, 1.5, uP2));
  vec3 col = uBg + ramp(0.3) * glow * 0.6 * uIntensity;
  col = mix(col, ramp(0.5 + 0.5 * inner) * (1.1 - 0.4 * d), body * uIntensity);
  return col;
}


// ---------------------------------------------------- looks, second set ----
// Calm, single-subject looks: one soft form in a lot of dark space.

float sdBox(vec2 p, vec2 b){ vec2 d = abs(p) - b; return length(max(d, 0.0)) + min(max(d.x, d.y), 0.0); }

// 8 Cross: a soft cross of light with a breathing glow and a little haze.
vec3 lookCross(vec2 p){
  float r = R();
  float s = mix(0.6, 1.4, uP1);
  vec2 q = p / s + uWarp * 0.03 * vec2(fbm(p * 2.0, r), fbm(p * 2.0 + 4.0, r));
  float w = mix(0.018, 0.045, uSoftness);
  float d = min(sdBox(q - vec2(0.0, -0.05), vec2(w, 0.36)),
                sdBox(q - vec2(0.0, 0.14), vec2(0.17, w)));
  float breathe = 1.0 + 0.1 * uMotion * sin(loopAngle());
  float core = (1.0 - smoothstep(-0.01, mix(0.004, 0.03, uSoftness), d));
  float glow = exp(-max(d, 0.0) * mix(30.0, 5.0, uP2)) * breathe;
  float haze = 0.5 + 0.5 * fbm(p * 1.3, r);
  vec3 col = uBg + ramp(0.25) * haze * 0.18 * uIntensity * exp(-length(p) * 2.0);
  col += ramp(0.65) * glow * uIntensity * 0.9;
  col += ramp(0.95) * core * uIntensity * 0.85;
  return col;
}

// 9 Bands: a glowing sphere crossed by horizontal bands of light.
vec3 lookBands(vec2 p){
  float r = R();
  float rad = mix(0.2, 0.45, uP1);
  float d = length(p) / rad;
  float inside = (1.0 - smoothstep(1.0 - mix(0.02, 0.35, uSoftness), 1.0, d));
  float y = clamp(p.y / rad, -1.0, 1.0);
  float lat = asin(y);
  float bend = uWarp * 0.6 * fbm(p * 1.5, r);
  float count = floor(mix(3.0, 12.0, uP2));
  float band = 0.5 + 0.5 * sin(lat * count * 2.0 + bend * 3.0 - loopAngle());
  band = pow(band, mix(4.0, 1.2, uSoftness));
  float shade = sqrt(max(1.0 - d * d, 0.0));
  float rim = exp(-abs(d - 1.0) * 14.0) * 0.35;
  float outer = exp(-max(d - 1.0, 0.0) * 5.0) * 0.25;
  vec3 col = uBg + ramp(0.3) * outer * uIntensity;
  col += ramp(0.45 + 0.5 * band) * band * inside * (0.35 + 0.65 * shade) * uIntensity;
  col += ramp(0.8) * rim * uIntensity;
  return col;
}

// 10 Vortex: soft spiral arms turning around the centre.
vec3 lookVortex(vec2 p){
  float r = R();
  float rr = length(p) + 1e-4;
  float a = atan(p.y, p.x);
  float arms = floor(mix(1.0, 4.99, uP1));
  float twist = mix(1.0, 6.0, uP2);
  float n = uWarp * 0.8 * fbm(p * 1.8, r);
  float s = 0.5 + 0.5 * sin(arms * a + twist * log(rr) * 2.0 - loopAngle() + n * 3.0);
  s = pow(s, mix(5.0, 1.5, uSoftness));
  float fall = exp(-rr * mix(5.0, 1.6, uIntensity * 0.6)) * smoothstep(0.0, 0.08, rr);
  vec3 col = uBg + ramp(0.4 + 0.5 * s * fall) * s * fall * uIntensity * 1.4;
  col += ramp(1.0) * exp(-rr * 18.0) * 0.4 * uIntensity;
  return col;
}

// 11 Sphere: a rotating globe made of points of light.
vec3 lookSphere(vec2 p){
  float R0 = 0.34;                       // size comes from the global Scale
  float r2 = dot(p, p);
  float inside = step(r2, R0 * R0);
  float z = sqrt(max(R0 * R0 - r2, 0.0));
  float th = TAU * uPhase * uCycles * 0.5 + uSeed;   // half a turn per cycle
  float N = floor(mix(10.0, 34.0, uP1));
  float dotR = mix(0.15, 0.45, uP2);
  vec3 col = uBg;
  for (int side = 0; side < 2; side++){
    float zz = side == 0 ? z : -z;
    vec3 q = vec3(p, zz) / R0;
    // tilt a little towards the viewer, then spin around the vertical axis
    float t = 0.35 + uWarp * 0.3;
    q = vec3(q.x, q.y * cos(t) - q.z * sin(t), q.y * sin(t) + q.z * cos(t));
    q = vec3(q.x * cos(th) + q.z * sin(th), q.y, -q.x * sin(th) + q.z * cos(th));
    float lat = asin(clamp(q.y, -1.0, 1.0));
    float lon = atan(q.z, q.x);
    float v = (lat / 3.14159 + 0.5) * N;
    float M = 2.0 * N;
    float u = (lon / TAU + 0.5) * M;
    vec2 cell = vec2((fract(u) - 0.5) * cos(lat) * 2.0, fract(v) - 0.5);
    float d = length(cell);
    float aa = mix(0.06, 0.25, uSoftness);
    float dots = (1.0 - smoothstep(dotR - aa, dotR + aa, d));
    float depth = side == 0 ? 1.0 : 0.22;
    float facing = side == 0 ? (0.45 + 0.55 * z / R0) : 0.6;
    col += ramp(0.35 + 0.6 * (0.5 + 0.5 * q.y)) * dots * depth * facing * inside * uIntensity * 1.2;
  }
  float d = sqrt(r2) / R0;
  col += ramp(0.5) * exp(-abs(d - 1.0) * 10.0) * 0.18 * uIntensity;
  return col;
}

// 12 Pools: sharp-edged patches of light, like sun through leaves.
vec3 lookPools(vec2 p){
  float r = R();
  float f = fbm(p * 1.4 + uWarp * 0.6 * vec2(fbm(p * 0.7, r), fbm(p * 0.7 + 5.0, r)), r);
  float t = mix(0.35, -0.25, uP1);
  float edge = mix(0.01, 0.2, uSoftness);
  float m = smoothstep(t, t + edge, f);
  float glow = exp(-max(t - f, 0.0) * mix(30.0, 6.0, uP2)) * uP2;
  vec3 col = uBg + ramp(0.25) * glow * 0.4 * uIntensity;
  col = mix(col, ramp(0.55 + 0.6 * (f - t)), m * uIntensity);
  return col;
}

// 13 Beams: long, soft diagonal streaks of light drifting slowly.
vec3 lookBeams(vec2 p){
  float r = R();
  float a = 1.05;
  vec2 q = mat2(cos(a), sin(a), -sin(a), cos(a)) * p;
  float count = floor(mix(1.0, 5.0, uP1));
  float len = mix(0.25, 0.9, uP2);
  vec3 col = uBg;
  for (int i = 0; i < 5; i++){
    float fi = float(i);
    if (fi >= count) break;
    float c = (fi - (count - 1.0) * 0.5) * 0.32 + 0.08 * uMotion * sin(loopAngle() + fi * 1.7);
    float w = mix(0.025, 0.09, uSoftness) * (0.7 + 0.6 * fract(sin(fi * 12.9898 + uSeed) * 43758.5));
    float x = q.x - c + uWarp * 0.05 * fbm(vec2(q.y * 1.2, fi), r);
    float beam = exp(-pow(x / w, 2.0)) * exp(-pow(q.y / len, 2.0));
    float flick = 0.75 + 0.25 * fbm(vec2(q.y * 2.0 + fi * 3.0, fi), r);
    col += ramp(0.35 + 0.15 * fi) * beam * flick * uIntensity;
    col += ramp(1.0) * beam * beam * 0.35 * uIntensity;
  }
  return col;
}

// 14 Chrome: a slow, glossy metal surface reflecting a soft studio light.
float chromeH(vec2 p, float r){
  vec2 q = vec2(fbm(p * 0.6, r), fbm(p * 0.6 + vec2(4.1, 2.3), r));
  return fbm(p * 0.8 + uWarp * 1.5 * q, r);
}
vec3 lookChrome(vec2 p){
  float r = R() * 0.5;
  float e = 0.01;
  float h = chromeH(p, r);
  float hx = chromeH(p + vec2(e, 0.0), r);
  float hy = chromeH(p + vec2(0.0, e), r);
  float bump = mix(0.35, 0.08, uSoftness);
  vec3 n = normalize(vec3(-(hx - h) / e * bump, -(hy - h) / e * bump, 1.0));
  vec3 rf = reflect(vec3(0.0, 0.0, -1.0), n);
  float key = pow(max(dot(rf, normalize(vec3(-0.45, 0.65, 0.6))), 0.0), mix(60.0, 10.0, uSoftness));
  float fill = pow(max(dot(rf, normalize(vec3(0.6, -0.35, 0.7))), 0.0), 4.0) * 0.25;
  float strip = (1.0 - smoothstep(0.0, 0.08, abs(rf.y - 0.25))) * 0.25;
  float trough = smoothstep(-0.5, 0.6, h);
  trough *= trough;
  vec3 body = ramp(0.15 + 0.5 * (0.5 + 0.5 * h)) * 0.45 * trough;
  vec3 irid = ramp(fract(dot(n.xy, vec2(1.6, 0.9)) * 0.9 + h * 0.6)) * uP2 * 0.5 * trough;
  vec3 col = uBg + body + irid;
  col += ramp(1.0) * (key * mix(0.4, 1.6, uP1) + strip * uP1) + ramp(0.7) * fill;
  return col * uIntensity;
}

// 15 Horizon: a glow rising from below a low horizon line.
vec3 lookHorizon(vec2 p){
  float r = R();
  float y0 = mix(-0.5, 0.05, uP1);
  float wav = uWarp * 0.06 * fbm(vec2(p.x * 1.2, 0.0), r);
  float d = p.y - y0 - wav;
  float reach = mix(9.0, 2.0, uP2);
  float light = (d > 0.0 ? exp(-d * reach) : 1.0 + min(-d, 0.6) * 0.8);
  light *= exp(-p.x * p.x * mix(2.5, 0.6, uSoftness));
  float shimmer = 0.85 + 0.15 * fbm(vec2(p.x * 3.0, d * 2.0), r);
  float v = clamp(light * 0.75, 0.0, 1.0);
  return uBg + ramp(0.2 + 0.8 * v * v) * light * shimmer * uIntensity * 0.9;
}

// The three additional Orbit patterns share the same palette and closed loop.
vec3 lookOrbit(vec2 p){
  float t = loopAngle();
  float travel = sin(t) * uMotion;
  float roll = cos(t) * uMotion;
  float curl = sin(p.y * 6.0 + travel + uSeed) * uWarp;
  float x = sin(p.x * (3.0 + uP1 * 8.0) + curl + travel + 0.3 * cos(p.y * 4.0 - roll));
  float y = sin(p.y * (3.0 + uP2 * 8.0) + cos(p.x * 4.0 + roll) * uWarp - travel);
  float level = 0.5 + 0.5 * x;
  if (uLook == 17) level = 0.5 + 0.5 * sin(length(p) * (8.0 + 26.0 * uP1) - 2.0 * travel + curl * uP2);
  if (uLook == 18) level *= 0.5 + 0.5 * y;
  return mix(uBg, ramp(level), uIntensity * level);
}

vec3 look(vec2 p){
  // global transform: rotate, then scale
  float ca = cos(uAngle), sa = sin(uAngle);
  p = (mat2(ca, sa, -sa, ca) * p) / max(uScale, 0.05);
  if (uLook == 0) return lookAurora(p);
  if (uLook == 1) return lookFlow(p);
  if (uLook == 2) return lookMesh(p);
  if (uLook == 3) return lookRays(p);
  if (uLook == 4) return lookLines(p);
  if (uLook == 5) return lookBokeh(p);
  if (uLook == 6) return lookSmoke(p);
  if (uLook == 7) return lookOrb(p);
  if (uLook == 8) return lookCross(p);
  if (uLook == 9) return lookBands(p);
  if (uLook == 10) return lookVortex(p);
  if (uLook == 11) return lookSphere(p);
  if (uLook == 12) return lookPools(p);
  if (uLook == 13) return lookBeams(p);
  if (uLook == 14) return lookChrome(p);
  if (uLook == 15) return lookHorizon(p);
  return lookOrbit(p);
}

// -------------------------------------------------------------- finishes ---

// Every finish is written as "take n samples of the look, then combine them".
// There is exactly ONE call to look() below, inside a loop whose length comes
// from a uniform, so the compiled shader stays small no matter how many looks
// and finishes exist (each call site would otherwise inline every look).
vec3 finish(vec2 p){
  float amt = uFinishAmt;
  float cell = mix(0.012, 0.12, uFinishSize);
  int n = 1;
  if (uFinish == 2 || uFinish == 3 || uFinish == 9) n = 2;
  else if (uFinish == 4) n = 3;
  else if (uFinish == 7 || uFinish == 8) n = 9;

  // per-finish values shared by the sampling loop and the combine step
  float u = 0.0;
  vec2 htCenter = p, htCell = vec2(0.0);
  vec2 mosaicCenter = p, mosaicF = vec2(0.0);
  vec2 prismOff = vec2(0.0);
  vec2 mirrorQ = p;
  float wave = 0.0;
  float blurRad = 0.0;
  float edge = 1.0;
  vec2 panelOff = vec2(0.0);

  if (uFinish == 1){ u = fract(p.x / cell); }
  else if (uFinish == 2){
    mat2 rot = mat2(0.7071, 0.7071, -0.7071, 0.7071);
    vec2 gr = rot * (p / cell);
    htCell = fract(gr) - 0.5;
    htCenter = transpose(rot) * (floor(gr) + 0.5) * cell;
  }
  else if (uFinish == 3){ mosaicCenter = (floor(p / cell) + 0.5) * cell; mosaicF = fract(p / cell); }
  else if (uFinish == 4){ prismOff = normalize(p + 1e-4) * amt * 0.03 * (0.3 + length(p)); }
  else if (uFinish == 5){
    float d = length(p);
    wave = sin(d * mix(20.0, 70.0, 1.0 - uFinishSize) - loopAngle() * 2.0);
  }
  else if (uFinish == 6){ u = fract(p.y / (cell * 0.6)); }
  else if (uFinish == 7){ blurRad = amt * mix(0.015, 0.08, uFinishSize); }
  else if (uFinish == 8){ blurRad = mix(0.03, 0.12, uFinishSize); }
  else if (uFinish == 9){ mirrorQ = vec2(abs(p.x), uFinishSize >= 0.5 ? abs(p.y) : p.y); }
  else if (uFinish == 10){
    float w = mix(0.08, 0.4, uFinishSize);
    float id = floor(p.x / w);
    float uu = fract(p.x / w);
    panelOff = (vec2(hash12(vec2(id, 3.1)), hash12(vec2(id, 7.7))) - 0.5) * amt * vec2(0.08, 0.35);
    edge = smoothstep(0.0, 0.04, uu) * (1.0 - smoothstep(0.96, 1.0, uu));
  }

  vec3 first = vec3(0.0), rest = vec3(0.0);
  for (int i = 0; i < n; i++){
    float fi = float(i);
    vec2 q = p;
    vec3 w = vec3(1.0);
    if (uFinish == 1) q = p + vec2((u - 0.5) * cell * 2.5 * amt, 0.0);
    else if (uFinish == 2) q = i == 0 ? htCenter : p;
    else if (uFinish == 3) q = i == 0 ? mosaicCenter : p;
    else if (uFinish == 4){
      q = i == 0 ? p + prismOff : (i == 1 ? p : p - prismOff);
      w = i == 0 ? vec3(1.0, 0.0, 0.0) : (i == 1 ? vec3(0.0, 1.0, 0.0) : vec3(0.0, 0.0, 1.0));
    }
    else if (uFinish == 5){ float d = length(p); q = p + (p / max(d, 1e-3)) * wave * amt * 0.012; }
    else if (uFinish == 6) q = p + vec2(0.0, (u - 0.5) * cell * 1.2 * amt);
    else if (uFinish == 7){
      float a = fi * 2.39996;
      q = p + sqrt((fi + 0.5) / 9.0) * blurRad * vec2(cos(a), sin(a));
    }
    else if (uFinish == 8 && i > 0){
      float k = fi - 1.0;
      float a = k * 2.39996;
      q = p + sqrt((k + 0.5) / 8.0) * blurRad * vec2(cos(a), sin(a));
    }
    else if (uFinish == 9) q = i == 0 ? p : mirrorQ;
    else if (uFinish == 10) q = p + panelOff;

    vec3 c = look(q) * w;
    if (i == 0) first = c; else rest += c;
  }

  if (uFinish == 1){                       // Reeded glass (vertical flutes)
    float shade = 0.85 + 0.25 * sin(u * 3.14159) - 0.1 * smoothstep(0.92, 1.0, u);
    return first * mix(1.0, shade, min(amt * 2.0, 1.0));
  }
  if (uFinish == 2){                       // Halftone dots
    vec3 c = first;
    float lum = dot(c, vec3(0.299, 0.587, 0.114));
    float d = length(htCell);
    float dotR = sqrt(clamp(lum * 1.15, 0.0, 1.0)) * 0.62;
    float m = (1.0 - smoothstep(dotR - 0.04, dotR + 0.04, d));
    vec3 ht = mix(uBg * 0.6, c * 1.15, m);
    return mix(rest, ht, amt);
  }
  if (uFinish == 3){                       // Mosaic tiles
    if (amt <= 0.0) return rest;
    vec2 f = mosaicF;
    float e = min(min(f.x, 1.0 - f.x), min(f.y, 1.0 - f.y));
    float bevel = smoothstep(0.0, 0.12, e);
    vec3 c = first * (0.75 + 0.25 * bevel + 0.08 * (f.x - f.y));
    return c * amt + rest * (1.0 - amt);
  }
  if (uFinish == 4) return first + rest;   // Prism / chromatic split
  if (uFinish == 5) return first + wave * amt * 0.04;   // Water ripples
  if (uFinish == 6) return first * mix(1.0, 0.8 + 0.3 * sin(u * 3.14159), amt);   // Blinds
  if (uFinish == 7) return (first + rest) / 9.0;        // Frosted glass
  if (uFinish == 8){                       // Bloom: glow around the bright parts
    vec3 hi = max(rest / 8.0 - 0.5, 0.0);
    return first + hi * amt;
  }
  if (uFinish == 9) return mix(first, rest, amt);       // Mirror
  if (uFinish == 10) return first * mix(1.0, 0.82 + 0.18 * edge, amt);   // Panels
  return first;
}

// ------------------------------------------------------------------ post ---


void main(){
  vec2 frag = vec2(gl_FragCoord.x, uRes.y - gl_FragCoord.y);
  vec2 p = (frag - 0.5 * uRes) / uRes.y;
  vec3 col = finish(p);
  if (uRaw == 1){ outColor = vec4(max(col, 0.0), 1.0); return; }
  outColor = vec4(postProcess(col, frag, p), 1.0);
}
#endif

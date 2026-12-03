// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Peek-MBG-Commercial
// Dual-licensed, with additional GPL terms (attribution, names). See LICENSING.md.

// Catalogue: looks (base scenes), finishes (surface treatments), palettes and
// curated presets. Order of LOOKS / FINISHES must match the shader's indices.

export const LOOKS = [
  { id: 'aurora', name: 'Aurora', p1: 'Curtain height', p2: 'Streaks',
    d: { scale: 1, detail: 4, warp: 0.6, motion: 0.5, intensity: 1.1, softness: 0.5, p1: 0.6, p2: 0.5 } },
  { id: 'flow', name: 'Flow', p1: 'Gloss', p2: 'Ribbons',
    d: { scale: 2, detail: 3, warp: 0.6, motion: 0.4, intensity: 1, softness: 0.6, p1: 0.4, p2: 0.2 } },
  { id: 'mesh', name: 'Mesh', p1: 'Sharpness', p2: 'Edge fade',
    d: { scale: 1, detail: 3, warp: 0.5, motion: 0.6, intensity: 1, softness: 0.5, p1: 0.3, p2: 0.2 } },
  { id: 'rays', name: 'Rays', p1: 'Halo ring', p2: 'Source height',
    d: { scale: 1, detail: 4, warp: 0.6, motion: 0.5, intensity: 1, softness: 0.4, p1: 0.4, p2: 0.75 } },
  { id: 'lines', name: 'Lines', p1: 'Line count', p2: 'Spread',
    d: { scale: 1, detail: 3, warp: 0.6, motion: 0.5, intensity: 0.8, softness: 0.3, p1: 0.5, p2: 0.45 } },
  { id: 'bokeh', name: 'Bokeh', p1: 'Light size', p2: 'Rim',
    d: { scale: 1, detail: 3, warp: 0.55, motion: 0.4, intensity: 0.9, softness: 0.5, p1: 0.35, p2: 0.4 } },
  { id: 'smoke', name: 'Smoke', p1: 'Highlights', p2: 'Top light',
    d: { scale: 1, detail: 5, warp: 0.6, motion: 0.45, intensity: 0.9, softness: 0.4, p1: 0.4, p2: 0.5 } },
  { id: 'orb', name: 'Orb', p1: 'Size', p2: 'Glow reach',
    d: { scale: 1, detail: 4, warp: 0.5, motion: 0.5, intensity: 1, softness: 0.4, p1: 0.55, p2: 0.5 } },
  // Second set: calm, single-subject looks with a lot of dark space.
  { id: 'cross', name: 'Cross', p1: 'Size', p2: 'Glow reach',
    d: { scale: 1, detail: 3, warp: 0.3, motion: 0.5, intensity: 1, softness: 0.4, p1: 0.5, p2: 0.5 } },
  { id: 'bands', name: 'Bands', p1: 'Size', p2: 'Band count',
    d: { scale: 1, detail: 3, warp: 0.3, motion: 0.5, intensity: 1, softness: 0.45, p1: 0.55, p2: 0.4 } },
  { id: 'vortex', name: 'Vortex', p1: 'Arms', p2: 'Twist',
    d: { scale: 1, detail: 3, warp: 0.4, motion: 0.5, intensity: 1, softness: 0.5, p1: 0.3, p2: 0.4 } },
  { id: 'sphere', name: 'Sphere', p1: 'Dot density', p2: 'Dot size',
    d: { scale: 1, detail: 3, warp: 0.3, motion: 0.5, intensity: 1, softness: 0.3, p1: 0.5, p2: 0.35 } },
  { id: 'pools', name: 'Pools', p1: 'Coverage', p2: 'Glow',
    d: { scale: 1, detail: 4, warp: 0.5, motion: 0.45, intensity: 1, softness: 0.25, p1: 0.4, p2: 0.4 } },
  { id: 'beams', name: 'Beams', p1: 'Beam count', p2: 'Length',
    d: { scale: 1, detail: 3, warp: 0.5, motion: 0.5, intensity: 1, softness: 0.5, p1: 0.5, p2: 0.6 } },
  { id: 'chrome', name: 'Chrome', p1: 'Gloss', p2: 'Iridescence',
    d: { scale: 1.9, detail: 2, warp: 0.6, motion: 0.1, intensity: 1, softness: 0.4, p1: 0.75, p2: 0.3 } },
  { id: 'horizon', name: 'Horizon', p1: 'Height', p2: 'Glow reach',
    d: { scale: 1, detail: 3, warp: 0.4, motion: 0.3, intensity: 1, softness: 0.4, p1: 0.25, p2: 0.4 } },
];

export const FINISHES = [
  { id: 'none', name: 'None' },
  { id: 'reeded', name: 'Reeded glass' },
  { id: 'halftone', name: 'Halftone' },
  { id: 'mosaic', name: 'Mosaic' },
  { id: 'prism', name: 'Prism' },
  { id: 'ripple', name: 'Ripple' },
  { id: 'blinds', name: 'Blinds' },
  { id: 'frosted', name: 'Frosted' },
  { id: 'bloom', name: 'Bloom' },
  { id: 'mirror', name: 'Mirror' },
  { id: 'panels', name: 'Panels' },
];

// [c0, c1, c2, c3, background] — dark to light works best for most looks.
export const PALETTES = [
  { name: 'Deep Sea', c: ['#06213f', '#0b6e8f', '#38c6c0', '#d8fff3'], bg: '#020611' },
  { name: 'Ember', c: ['#2a0602', '#a3260b', '#f2701d', '#ffd59a'], bg: '#080201' },
  { name: 'Lavender', c: ['#1d1040', '#6b4bb8', '#c79bf2', '#fbe9ff'], bg: '#07040f' },
  { name: 'Northern', c: ['#063b2a', '#11a36f', '#5ef0c0', '#c9b6ff'], bg: '#01060a' },
  { name: 'Gold Hour', c: ['#2b1a05', '#9b6a14', '#e8b649', '#fff4d1'], bg: '#070401' },
  { name: 'Rose', c: ['#3a0b24', '#b8336a', '#f28fb4', '#ffe3ee'], bg: '#0a0207' },
  { name: 'Midnight', c: ['#0a0f2e', '#24348f', '#5a7bea', '#cfe0ff'], bg: '#02030a' },
  { name: 'Mono', c: ['#111111', '#555555', '#aaaaaa', '#f2f2f2'], bg: '#000000' },
  { name: 'Sunrise', c: ['#3b0f4f', '#d1406a', '#f7a35c', '#fff1c1'], bg: '#0b0310' },
  { name: 'Glacier', c: ['#0c2233', '#4f8fb3', '#a9d8ea', '#ffffff'], bg: '#03080d' },
  { name: 'Olive', c: ['#1b2108', '#5c6b1f', '#b2bf5a', '#f1f4d0'], bg: '#050602' },
  { name: 'Crimson', c: ['#1a0005', '#6e0015', '#d1213d', '#ff9aa6'], bg: '#050001' },
  // Deeper, darker tones
  { name: 'Copper', c: ['#1f0c04', '#7a3814', '#c9773b', '#f6c79a'], bg: '#050201' },
  { name: 'Cobalt', c: ['#030a2b', '#0f2fa8', '#3d6ff2', '#c4d6ff'], bg: '#01020a' },
  { name: 'Oxblood', c: ['#140203', '#4d0a10', '#9b1c24', '#e8857a'], bg: '#040001' },
  { name: 'Saffron', c: ['#241303', '#8a4d07', '#e3992a', '#ffe2a3'], bg: '#060300' },
  { name: 'Jade', c: ['#031a14', '#0c5c45', '#2fae86', '#b9f0d8'], bg: '#010504' },
  { name: 'Plum', c: ['#1a0620', '#55165f', '#a347a8', '#f0c2ec'], bg: '#050107' },
  { name: 'Steel', c: ['#0b0f14', '#3a4652', '#8e9aa6', '#eef2f5'], bg: '#020304' },
  { name: 'Violet Night', c: ['#0d0626', '#3a1d8f', '#7d5cf0', '#ddd2ff'], bg: '#02010a' },
];

export const DEFAULT_STATE = {
  look: 'flow', finish: 'none',
  colors: [...PALETTES[0].c], bg: PALETTES[0].bg,
  ...LOOKS[1].d,
  cycles: 1, angle: 0, seed: 1.3,
  finishAmt: 0.6, finishSize: 0.35,
  grain: 0.15, vignette: 0.4, contrast: 1, saturation: 1, brightness: 1,
  space: 0, spaceSize: 0.5,   // 0 = off, so older designs look exactly the same
  soften: 0, glow: 0, glowSize: 0.5, streak: 0,   // lens: all 0 = off (single pass, as before)
  loopSecs: 10,
};

const P = (name) => PALETTES.find((p) => p.name === name);
const preset = (name, look, palette, extra = {}) => ({
  name,
  state: {
    ...DEFAULT_STATE, ...LOOKS.find((l) => l.id === look).d,
    look, colors: [...P(palette).c], bg: P(palette).bg, ...extra,
  },
});

// a preset with its own colours instead of a named palette
const presetC = (name, look, colors, bg, extra = {}) => ({
  name,
  state: { ...DEFAULT_STATE, ...LOOKS.find((l) => l.id === look).d, look, colors: [...colors], bg, ...extra },
});

export const PRESETS = [
  preset('Silk Deep Sea', 'flow', 'Deep Sea', { p1: 0.5, p2: 0.15 }),
  preset('Chrome Rose', 'flow', 'Rose', { p1: 0.8, p2: 0.45, warp: 0.7, softness: 0.45, seed: 4.2 }),
  preset('Northern Lights', 'aurora', 'Northern', { seed: 2.1 }),
  preset('Lilac Flutes', 'mesh', 'Lavender', { finish: 'reeded', finishAmt: 0.8, finishSize: 0.3 }),
  preset('Golden Rays', 'rays', 'Gold Hour', { p1: 0.35 }),
  preset('Line Tide', 'lines', 'Midnight', { p1: 0.7, warp: 0.8 }),
  preset('Warm Bokeh', 'bokeh', 'Ember', { p1: 0.3 }),
  preset('Morning Haze', 'smoke', 'Glacier', { p2: 0.8 }),
  preset('Sunrise Orb', 'orb', 'Sunrise', { finish: 'ripple', finishAmt: 0.4, finishSize: 0.3 }),
  preset('Ember Halftone', 'smoke', 'Ember', { finish: 'halftone', finishAmt: 1, finishSize: 0.2, p1: 0.8 }),
  preset('Crimson Panels', 'flow', 'Crimson', { finish: 'blinds', finishAmt: 0.8, finishSize: 0.5, p2: 0.4 }),
  preset('Olive Mosaic', 'mesh', 'Olive', { finish: 'mosaic', finishAmt: 1, finishSize: 0.25, motion: 0.8 }),
  // Second set: calm, single subject, lots of space
  preset('Light Cross', 'cross', 'Gold Hour', { finish: 'reeded', finishAmt: 0.5, finishSize: 0.1, space: 0.6 }),
  preset('Cobalt Bands', 'bands', 'Cobalt', { finish: 'frosted', finishAmt: 0.5, finishSize: 0.3 }),
  preset('Plum Vortex', 'vortex', 'Plum', { space: 0.5 }),
  preset('Jade Sphere', 'sphere', 'Jade', {}),
  preset('Saffron Pools', 'pools', 'Saffron', { space: 0.4, spaceSize: 0.6 }),
  preset('Copper Beams', 'beams', 'Copper', { finish: 'bloom', finishAmt: 0.6, finishSize: 0.5 }),
  preset('Quiet Silk', 'flow', 'Steel', { p1: 0.9, warp: 0.4, scale: 2.6, softness: 0.8, intensity: 0.85, space: 0.9, spaceSize: 0.4, finish: 'frosted', finishAmt: 0.6, finishSize: 0.4 }),
  preset('Oxblood Panels', 'mesh', 'Oxblood', { finish: 'panels', finishAmt: 0.7, finishSize: 0.4, space: 0.5 }),
  preset('Violet Mirror', 'smoke', 'Violet Night', { finish: 'mirror', finishAmt: 1, finishSize: 0.2, space: 0.5 }),
  // Third set: lens presets, tuned to slow motion, deep blacks and soft light
  presetC('Glow Field', 'mesh', ['#02100c', '#0b5c47', '#3fe0b0', '#d9c8ff'], '#010403', { p1: 0.25, p2: 0.8, motion: 0.35, warp: 0.4, intensity: 0.8, space: 0.85, spaceSize: 0.45, soften: 0.5, glow: 0.45, glowSize: 0.6, grain: 0.08, vignette: 0.6 }),
  presetC('Ember Cross', 'cross', ['#1a0203', '#6e0c12', '#d23a2c', '#fff0e8'], '#040001', { intensity: 0.75, finish: 'reeded', finishAmt: 0.5, finishSize: 0.08, soften: 0.15, glow: 0.8, glowSize: 0.75, streak: 0.45 }),
  presetC('Liquid Gold', 'chrome', ['#040302', '#3a2508', '#b07d22', '#fff0c8'], '#010100', { p2: 0.2, soften: 0.05, glow: 0.3 }),
  preset('Silver Chrome', 'chrome', 'Steel', { p2: 0.75, soften: 0.05, glow: 0.25 }),
  preset('Cobalt Halo', 'bands', 'Cobalt', { soften: 0.3, glow: 0.55, glowSize: 0.5, angle: -8, intensity: 0.9 }),
  preset('Plum Swirl', 'vortex', 'Plum', { soften: 0.3, glow: 0.5, space: 0.4 }),
  preset('Ember Horizon', 'horizon', 'Ember', { soften: 0.4, glow: 0.4, glowSize: 0.6 }),
  preset('Blue Horizon', 'horizon', 'Cobalt', { p1: 0.15, soften: 0.4, glow: 0.4, finish: 'halftone', finishAmt: 0.5, finishSize: 0.1 }),
];

export function hexToRgb(hex) {
  const h = hex.replace('#', '');
  const n = parseInt(h.length === 3 ? h.split('').map((c) => c + c).join('') : h, 16);
  return [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255];
}

const rnd = (a, b) => a + Math.random() * (b - a);
const pick = (arr) => arr[Math.floor(Math.random() * arr.length)];

// Randomise within ranges that keep results usable as a worship background.
export function randomize(state, { keepLook = false, keepPalette = false } = {}) {
  const look = keepLook ? LOOKS.find((l) => l.id === state.look) : pick(LOOKS);
  const pal = keepPalette ? { c: state.colors, bg: state.bg } : pick(PALETTES);
  const finish = Math.random() < 0.65 ? 'none' : pick(FINISHES.slice(1)).id;
  return {
    ...state, ...look.d,
    look: look.id, colors: [...pal.c], bg: pal.bg, finish,
    warp: rnd(0.3, 0.9), motion: rnd(0.3, 0.7), softness: rnd(0.2, 0.7),
    p1: rnd(0.15, 0.85), p2: rnd(0.15, 0.85), seed: +rnd(0, 20).toFixed(2),
    scale: look.d.scale * rnd(0.8, 1.3), finishAmt: rnd(0.4, 1), finishSize: rnd(0.15, 0.6),
    space: Math.random() < 0.5 ? +rnd(0.3, 0.7).toFixed(2) : 0, spaceSize: rnd(0.3, 0.7),
  };
}

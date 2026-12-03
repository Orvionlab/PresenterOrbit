// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Peek-MBG-Commercial
// Dual-licensed, with additional GPL terms (attribution, names). See LICENSING.md.
//
// Peek MBG: public API of the background engine. See docs/INTEGRATION.md.

import { Engine } from './engine.js';
import { normalizeDesign } from './design.js';

export { Engine } from './engine.js';
export { LOOKS, FINISHES, PALETTES, PRESETS, DEFAULT_STATE, randomize } from './looks.js';
export { encodeDesign, decodeDesign, normalizeDesign } from './design.js';
export { exportVideo, exportStill, supportedFormats } from './exporter.js';

export const VERSION = '0.2.1';
export const CREDIT = 'Backgrounds by Peek MBG Designer · Audiopeek';

/**
 * Play a design as a live, seamlessly looping background on a canvas.
 * The canvas is sized by your own CSS; the engine follows it.
 *
 * Rendering is capped at `maxWidth` pixels wide and scaled up by the browser;
 * soft motion backgrounds look the same and the GPU does far less work. With
 * `adaptive` on, the render resolution drops when frames come in too slowly
 * and climbs back when there is headroom, so a weak GPU never stalls.
 *
 * @param {HTMLCanvasElement} canvas
 * @param {object|string} design  design object or design code / designer URL
 * @param {object} [opts]
 * @param {boolean} [opts.autoplay=true]
 * @param {number}  [opts.quality=1]      starting resolution factor (0.1..1)
 * @param {number}  [opts.maxWidth=1920]  cap on the internal render width
 * @param {boolean} [opts.adaptive=true]  adjust resolution to the GPU's speed
 */
export function mount(canvas, design, { autoplay = true, quality = 1, maxWidth = 1920, adaptive = true } = {}) {
  const engine = new Engine(canvas);
  let state = normalizeDesign(design);
  let phase = 0;
  let playing = autoplay;
  let last = performance.now();
  let raf = 0;
  let alive = true;
  let scale = Math.min(1, Math.max(0.1, quality));
  let avg = 16.7;           // smoothed frame interval in ms
  let lastCheck = last;
  let skip = 2;             // frames to leave out of the average (start, tab return)
  const onVisible = () => { skip = 2; };
  document.addEventListener('visibilitychange', onVisible);

  const size = () => {
    const r = canvas.getBoundingClientRect();
    const dpr = Math.min(window.devicePixelRatio || 1, 2) * scale;
    const w = Math.max(2, Math.min(Math.round(r.width * dpr), Math.round(maxWidth * scale)));
    const h = Math.max(2, Math.round((w * r.height) / Math.max(r.width, 1)));
    engine.resize(w, h);
  };
  const ro = new ResizeObserver(size);
  ro.observe(canvas);
  size();

  const tick = (now) => {
    if (!alive) return;
    const ms = now - last;
    last = now;
    if (playing) phase = (phase + Math.min(0.1, ms / 1000) / state.loopSecs) % 1;
    engine.render(state, phase, Math.floor(phase * state.loopSecs * 30));

    if (adaptive) {
      if (skip > 0) { skip--; lastCheck = now; }
      else {
        // A very slow frame is exactly what we must react to, so it counts
        // fully; it also triggers a step down straight away.
        avg += (Math.min(ms, 2000) - avg) * 0.15;
        if (now - lastCheck > 1000 || ms > 200) {
          lastCheck = now;
          if (avg > 45 && scale > 0.3) { scale = Math.max(0.3, scale * 0.75); size(); }
          else if (avg < 20 && scale < 1) { scale = Math.min(1, scale * 1.1); size(); }
        }
      }
    }
    raf = requestAnimationFrame(tick);
  };
  raf = requestAnimationFrame(tick);

  return {
    /** Swap to another design (object or code) without recreating anything. */
    setDesign(next) { state = normalizeDesign(next); },
    get design() { return structuredClone(state); },
    play() { playing = true; },
    pause() { playing = false; },
    /** Jump to a position inside the loop, 0..1. */
    seek(p) { phase = ((p % 1) + 1) % 1; },
    get phase() { return phase; },
    /** Current render resolution factor (changes when adaptive). */
    get scale() { return scale; },
    destroy() {
      alive = false;
      cancelAnimationFrame(raf);
      ro.disconnect();
      document.removeEventListener('visibilitychange', onVisible);
      engine.gl.getExtension('WEBGL_lose_context')?.loseContext();
    },
  };
}

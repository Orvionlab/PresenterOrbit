import { Engine } from './lib/engine.js';
import { decodeDesign } from './lib/design.js';

const canvas = document.querySelector('canvas');
const code = location.hash.slice(1);
const state = decodeDesign(code);
// Keep the GPU buffer until toBlob has copied the rendered frame.
const engine = new Engine(canvas, { preserve: true, fixedDesign: state });
const fps = 30;
const interval = 1000 / fps;
const start = performance.now();
let lastFrame = -1;
let scale = 0.75;
let qualityCheck = start;

async function render() {
  const now = performance.now();
  const frame = Math.floor(Math.max(0, now - start) * fps / 1000);
  if (frame !== lastFrame && !engine.lost) {
    const phase = ((frame / fps) % state.loopSecs) / state.loopSecs;
    engine.resize(
      Math.max(2, Math.round(Math.min(canvas.clientWidth, 1280) * scale)),
      Math.max(2, Math.round(Math.min(canvas.clientHeight, 720) * scale)),
    );
    engine.render(state, phase, Math.floor(phase * state.loopSecs * fps));
    lastFrame = frame;
    const blob = await new Promise(resolve => canvas.toBlob(resolve, 'image/jpeg', 0.9));
    if (!blob) throw new Error('Could not read the live background frame');
    const response = await fetch('frame', {
      method: 'POST',
      headers: { 'X-Orbit-Design': code },
      body: blob,
    });
    if (response.status === 410) {
      setTimeout(render, 250);
      return;
    }
    if (!response.ok) throw new Error(await response.text());
  }
  const elapsed = performance.now() - now;
  if (now - qualityCheck >= 1000) {
    if (elapsed > interval) scale = Math.max(0.35, scale * 0.8);
    else if (elapsed < interval / 2) scale = Math.min(1, scale + 0.05);
    qualityCheck = now;
  }
  // The capture browser is offscreen. Let it service capture calls between draws.
  setTimeout(render, Math.max(8, interval - elapsed));
}

render();

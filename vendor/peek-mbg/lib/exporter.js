// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Peek-MBG-Commercial
// Dual-licensed, with additional GPL terms (attribution, names). See LICENSING.md.
// Presenter Orbit adaptation, 2026-12-02: prefer hardware video encoding.

import { Engine } from './engine.js';
import * as Mp4 from './vendor/mp4-muxer.mjs';
import * as Webm from './vendor/webm-muxer.mjs';

// Offline, frame-exact export. Each frame is rendered at phase i/N, so the
// last frame flows straight into the first and the file loops seamlessly in
// ProPresenter / Resolume / OBS. Nothing is captured in real time, so a slow
// machine just takes longer; it never drops frames.

const even = (n) => Math.max(2, Math.round(n / 2) * 2);

const AVC_CODECS = ['avc1.640034', 'avc1.640033', 'avc1.64002A', 'avc1.4D0034', 'avc1.42003E'];
const VP9_CODECS = ['vp09.00.51.08', 'vp09.00.41.08', 'vp8'];

async function pickCodec(format, width, height, fps, bitrate) {
  if (typeof VideoEncoder === 'undefined') {
    throw new Error('This browser has no WebCodecs video encoder. Use a recent Chrome or Edge.');
  }
  const list = format === 'mp4' ? AVC_CODECS : VP9_CODECS;
  for (const hardwareAcceleration of ['prefer-hardware', 'no-preference']) {
    for (const codec of list) {
      const config = { codec, width, height, bitrate, framerate: fps, latencyMode: 'quality', hardwareAcceleration };
      if (codec.startsWith('avc1')) config.avc = { format: 'avc' };
      try {
        const { supported } = await VideoEncoder.isConfigSupported(config);
        if (supported) return config;
      } catch { /* try next */ }
    }
  }
  return null;
}

export async function supportedFormats(width = 1920, height = 1080) {
  const out = [];
  if (await pickCodec('mp4', width, height, 30, 20e6).catch(() => null)) out.push('mp4');
  if (await pickCodec('webm', width, height, 30, 20e6).catch(() => null)) out.push('webm');
  return out;
}

/**
 * @param state   design state
 * @param opts    { width, height, fps, loops, format: 'mp4'|'webm', mbps }
 * @param onProgress (done, total, previewCanvas)
 * @param signal  AbortSignal
 * @returns Blob
 */
export async function exportVideo(state, opts, onProgress = () => {}, signal) {
  const width = even(opts.width), height = even(opts.height);
  const fps = opts.fps;
  const framesPerLoop = Math.max(2, Math.round(fps * state.loopSecs));
  const total = framesPerLoop * Math.max(1, opts.loops || 1);
  const bitrate = Math.round((opts.mbps || 25) * 1e6);

  let format = opts.format;
  let config = await pickCodec(format, width, height, fps, bitrate);
  if (!config && format === 'mp4') { format = 'webm'; config = await pickCodec('webm', width, height, fps, bitrate); }
  if (!config) throw new Error(`No supported video encoder for ${width}×${height} in this browser.`);

  const canvas = document.createElement('canvas');
  canvas.width = width; canvas.height = height;
  const engine = new Engine(canvas, { preserve: true });

  let muxer, target;
  if (format === 'mp4') {
    target = new Mp4.ArrayBufferTarget();
    muxer = new Mp4.Muxer({ target, video: { codec: 'avc', width, height, frameRate: fps }, fastStart: 'in-memory' });
  } else {
    target = new Webm.ArrayBufferTarget();
    muxer = new Webm.Muxer({ target, video: { codec: config.codec === 'vp8' ? 'V_VP8' : 'V_VP9', width, height, frameRate: fps } });
  }

  let encodeError = null;
  const encoder = new VideoEncoder({
    output: (chunk, meta) => muxer.addVideoChunk(chunk, meta),
    error: (e) => { encodeError = e; },
  });

  const frameDur = 1e6 / fps;
  const keyEvery = Math.max(1, Math.round(fps)); // 1 keyframe per second: clean seeking/looping
  try {
    encoder.configure(config);
    for (let i = 0; i < total; i++) {
      if (signal?.aborted) throw new DOMException('Export cancelled', 'AbortError');
      if (encodeError) throw encodeError;
      const f = i % framesPerLoop;
      engine.render(state, f / framesPerLoop, f);
      const frame = new VideoFrame(canvas, { timestamp: Math.round(i * frameDur), duration: Math.round(frameDur) });
      try { encoder.encode(frame, { keyFrame: i % keyEvery === 0 }); }
      finally { frame.close(); }
      while (encoder.encodeQueueSize > 6) {
        if (signal?.aborted) throw new DOMException('Export cancelled', 'AbortError');
        if (encodeError) throw encodeError;
        await new Promise((r) => setTimeout(r, 2));
      }
      if (i % 4 === 0 || i === total - 1) {
        onProgress(i + 1, total, canvas);
        await new Promise((r) => setTimeout(r, 0)); // let the UI breathe
      }
    }
    await encoder.flush();
    if (encodeError) throw encodeError;
    muxer.finalize();
  } finally {
    if (encoder.state !== 'closed') encoder.close();
    engine.gl.getExtension('WEBGL_lose_context')?.loseContext();
  }
  const type = format === 'mp4' ? 'video/mp4' : 'video/webm';
  return { blob: new Blob([target.buffer], { type }), format, codec: config.codec, width, height, frames: total };
}

export async function exportStill(state, width, height, phase = 0) {
  const canvas = document.createElement('canvas');
  canvas.width = even(width); canvas.height = even(height);
  const engine = new Engine(canvas, { preserve: true });
  engine.render(state, phase, 0);
  const blob = await new Promise((r) => canvas.toBlob(r, 'image/png'));
  engine.gl.getExtension('WEBGL_lose_context')?.loseContext();
  return blob;
}

export function download(blob, filename) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 10000);
}

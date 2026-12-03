// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Peek-MBG-Commercial
// Dual-licensed, with additional GPL terms (attribution, names). See LICENSING.md.

import { VERT, FRAG, DOWN_FRAG, BLUR_FRAG, COMP_FRAG } from './shader.js';
import { LOOKS, FINISHES, hexToRgb } from './looks.js';

// WebGL2 renderer around the uber shader. One instance per canvas: the live
// preview has one, exports and thumbnails use a second, off-screen one.
//
// Two paths:
// - Lens off (Soften, Glow and Streak all 0): one pass, exactly as before.
// - Lens on: the scene goes to a texture, is downsampled to 1/2, 1/4 and 1/8,
//   blurred there (defocus, glow, horizontal streak) and composited with the
//   shared post stage. Blurring at low resolution keeps this cheap.
export class Engine {
  constructor(canvas, { preserve = false, fixedDesign = null } = {}) {
    this.canvas = canvas;
    this.fixedDesign = fixedDesign;
    const gl = canvas.getContext('webgl2', {
      antialias: false, alpha: false, preserveDrawingBuffer: preserve,
      powerPreference: 'high-performance',
    });
    if (!gl) throw new Error('WebGL2 is not available in this browser.');
    this.gl = gl;
    this.lost = false;
    // The browser can drop the GPU context (driver reset, a frame that took too
    // long, too many contexts). Ask for it back and rebuild when it returns.
    canvas.addEventListener('webglcontextlost', (e) => { e.preventDefault(); this.lost = true; });
    canvas.addEventListener('webglcontextrestored', () => { this.#setup(); this.lost = false; });
    this.#setup();
  }

  #setup() {
    const gl = this.gl;
    // A playback canvas keeps one design, so the GPU only compiles its active branches.
    const sceneSource = this.fixedDesign ? FRAG
      .replace('uniform int   uLook;', `const int uLook = ${LOOKS.findIndex(look => look.id === this.fixedDesign.look)};`)
      .replace('uniform int   uFinish;', `const int uFinish = ${FINISHES.findIndex(finish => finish.id === this.fixedDesign.finish)};`) : FRAG;
    this.scene = this.#program(sceneSource);
    this.down = this.#program(DOWN_FRAG);
    this.blur = this.#program(BLUR_FRAG);
    this.comp = this.#program(COMP_FRAG);
    // kept for code that reads engine.program / engine.u
    this.program = this.scene.p;
    this.u = this.scene.u;

    this.vao = gl.createVertexArray();
    gl.bindVertexArray(this.vao);
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    // Float targets keep light above 1.0 for the glow; fall back to 8-bit.
    this.floatTargets = !!gl.getExtension('EXT_color_buffer_float');
    this.targets = null;
    this.targetSize = '';
  }

  #compile(type, src) {
    const gl = this.gl;
    const sh = gl.createShader(type);
    gl.shaderSource(sh, src);
    gl.compileShader(sh);
    if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
      throw new Error('Shader compile error:\n' + gl.getShaderInfoLog(sh));
    }
    return sh;
  }

  #program(fs) {
    const gl = this.gl;
    const p = gl.createProgram();
    gl.attachShader(p, this.#compile(gl.VERTEX_SHADER, VERT));
    gl.attachShader(p, this.#compile(gl.FRAGMENT_SHADER, fs));
    gl.bindAttribLocation(p, 0, 'aPos');
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
      throw new Error('Shader link error:\n' + gl.getProgramInfoLog(p));
    }
    const u = {};
    const n = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS);
    for (let i = 0; i < n; i++) {
      const name = gl.getActiveUniform(p, i).name;
      u[name] = gl.getUniformLocation(p, name);
    }
    return { p, u };
  }

  #target(w, h) {
    const gl = this.gl;
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    if (this.floatTargets) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, w, h, 0, gl.RGBA, gl.HALF_FLOAT, null);
    else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    const fb = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
    if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE && this.floatTargets) {
      // some drivers list the extension but can't render to it: go 8-bit
      gl.deleteFramebuffer(fb); gl.deleteTexture(tex);
      this.floatTargets = false;
      return this.#target(w, h);
    }
    return { tex, fb, w, h };
  }

  #ensureTargets(w, h) {
    const key = `${w}x${h}`;
    if (this.targets && this.targetSize === key) return this.targets;
    const gl = this.gl;
    if (this.targets) {
      for (const t of Object.values(this.targets)) { gl.deleteFramebuffer(t.fb); gl.deleteTexture(t.tex); }
    }
    const s = (d) => [Math.max(1, Math.round(w / d)), Math.max(1, Math.round(h / d))];
    this.targets = {
      S: this.#target(w, h),
      H1: this.#target(...s(2)),
      Q1: this.#target(...s(4)), Q2: this.#target(...s(4)),
      E1: this.#target(...s(8)), E2: this.#target(...s(8)), E3: this.#target(...s(8)),
    };
    this.targetSize = key;
    return this.targets;
  }

  resize(w, h) {
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
  }

  #draw(target, w, h) {
    const gl = this.gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, target ? target.fb : null);
    gl.viewport(0, 0, w, h);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  #sceneUniforms(state, phase, frame, w, h, raw) {
    const gl = this.gl, u = this.scene.u;
    gl.useProgram(this.scene.p);
    const f1 = (name, v) => { if (u[name]) gl.uniform1f(u[name], v); };
    const v3 = (name, hex) => { if (u[name]) gl.uniform3fv(u[name], hexToRgb(hex)); };
    gl.uniform2f(u.uRes, w, h);
    gl.uniform1i(u.uRaw, raw ? 1 : 0);
    f1('uPhase', phase);
    if (!this.fixedDesign) {
      gl.uniform1i(u.uLook, Math.max(0, LOOKS.findIndex((l) => l.id === state.look)));
      gl.uniform1i(u.uFinish, Math.max(0, FINISHES.findIndex((f) => f.id === state.finish)));
    }
    v3('uC0', state.colors[0]); v3('uC1', state.colors[1]);
    v3('uC2', state.colors[2]); v3('uC3', state.colors[3]);
    f1('uScale', state.scale);
    f1('uDetail', state.detail);
    f1('uWarp', state.warp);
    f1('uMotion', state.motion);
    f1('uCycles', Math.max(1, Math.round(state.cycles)));
    f1('uIntensity', state.intensity);
    f1('uSoftness', state.softness);
    f1('uP1', state.p1);
    f1('uP2', state.p2);
    f1('uAngle', (state.angle * Math.PI) / 180);
    f1('uSeed', state.seed);
    f1('uFinishAmt', state.finishAmt);
    f1('uFinishSize', state.finishSize);
    this.#postUniforms(u, state, frame);
  }

  #postUniforms(u, state, frame) {
    const gl = this.gl;
    const f1 = (name, v) => { if (u[name]) gl.uniform1f(u[name], v); };
    if (u.uBg) gl.uniform3fv(u.uBg, hexToRgb(state.bg));
    f1('uFrame', frame);
    f1('uGrain', state.grain);
    f1('uVignette', state.vignette);
    f1('uContrast', state.contrast);
    f1('uSaturation', state.saturation);
    f1('uBrightness', state.brightness);
    f1('uSpace', state.space ?? 0);
    f1('uSpaceSize', state.spaceSize ?? 0.5);
  }

  #downsample(src, dst) {
    const gl = this.gl, u = this.down.u;
    gl.useProgram(this.down.p);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, src.tex);
    gl.uniform1i(u.uTex, 0);
    gl.uniform2f(u.uRes, dst.w, dst.h);
    gl.uniform2f(u.uSrcTexel, 1 / src.w, 1 / src.h);
    this.#draw(dst, dst.w, dst.h);
  }

  // sigma in texels of src; horizontal when dx, else vertical
  #blur(src, dst, sigma, dx, threshold = 0) {
    const gl = this.gl, u = this.blur.u;
    gl.useProgram(this.blur.p);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, src.tex);
    gl.uniform1i(u.uTex, 0);
    gl.uniform2f(u.uRes, dst.w, dst.h);
    gl.uniform2f(u.uDir, dx ? 1 / src.w : 0, dx ? 0 : 1 / src.h);
    const s = Math.max(0.5, sigma);
    const reach = Math.ceil(3 * s);
    const stride = Math.max(1, reach / 48);
    gl.uniform1f(u.uSigma, s);
    gl.uniform1i(u.uTaps, Math.max(1, Math.ceil(reach / stride)));
    gl.uniform1f(u.uStride, stride);
    gl.uniform1f(u.uThreshold, threshold);
    this.#draw(dst, dst.w, dst.h);
  }

  // phase: 0..1 position inside the loop; frame: integer frame index (grain)
  render(state, phase, frame = 0) {
    if (this.lost || this.gl.isContextLost()) return;
    const gl = this.gl;
    const w = this.canvas.width, h = this.canvas.height;
    gl.bindVertexArray(this.vao);
    const soften = state.soften ?? 0, glow = state.glow ?? 0, streak = state.streak ?? 0;

    if (soften <= 0 && glow <= 0 && streak <= 0) {
      this.#sceneUniforms(state, phase, frame, w, h, false);
      this.#draw(null, w, h);
      return;
    }

    const T = this.#ensureTargets(w, h);
    this.#sceneUniforms(state, phase, frame, w, h, true);
    this.#draw(T.S, w, h);
    this.#downsample(T.S, T.H1);
    this.#downsample(T.H1, T.Q1);
    this.#downsample(T.Q1, T.E1);

    // Sizes are relative to the image height, so preview and export match.
    if (soften > 0) {
      const sigma = soften * 0.035 * T.Q1.h;
      this.#blur(T.Q1, T.Q2, sigma, true);
      this.#blur(T.Q2, T.Q1, sigma, false);
    }
    if (glow > 0) {
      const sigma = (0.03 + (state.glowSize ?? 0.5) * 0.12) * T.E1.h;
      this.#blur(T.E1, T.E2, sigma, true);
      this.#blur(T.E2, T.E3, sigma, false);
    }
    if (streak > 0) {
      this.#blur(T.E1, T.E2, 0.22 * T.E1.h * (16 / 9), true, 0.3);
    }

    const u = this.comp.u;
    gl.useProgram(this.comp.p);
    const bind = (unit, t, name) => {
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, t.tex);
      gl.uniform1i(u[name], unit);
    };
    bind(0, T.S, 'uScene'); bind(1, T.Q1, 'uSoftTex'); bind(2, T.E3, 'uGlowTex'); bind(3, T.E2, 'uStreakTex');
    gl.uniform2f(u.uRes, w, h);
    gl.uniform1f(u.uSoften, soften);
    gl.uniform1f(u.uGlow, glow);
    gl.uniform1f(u.uStreak, streak);
    this.#postUniforms(u, state, frame);
    this.#draw(null, w, h);
    gl.activeTexture(gl.TEXTURE0);
  }
}

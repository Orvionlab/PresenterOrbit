// Copyright (c) 2026 Daan Suijkerbuijk / Audiopeek
// SPDX-License-Identifier: GPL-3.0-or-later OR LicenseRef-Peek-MBG-Commercial
// Dual-licensed, with additional GPL terms (attribution, names). See LICENSING.md.

import { DEFAULT_STATE } from './looks.js';

// A design is a plain object of numbers and colours. It travels as a compact
// URL-safe "design code" (base64 of its JSON), the same code that the
// designer's "Copy link" and "Live link" put after `#d=`.

export function encodeDesign(design) {
  const json = JSON.stringify(design);
  const b64 = btoa(unescape(encodeURIComponent(json)));
  return b64.replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

// Accepts a bare code, a "#d=<code>" fragment or a full designer URL.
export function decodeDesign(input) {
  const m = String(input).match(/(?:#d=)?([\w-]+)$/);
  if (!m) throw new Error('Not a design code');
  const b64 = m[1].replace(/-/g, '+').replace(/_/g, '/');
  return normalizeDesign(JSON.parse(decodeURIComponent(escape(atob(b64)))));
}

// Fills in any fields missing from older or partial designs.
export function normalizeDesign(design = {}) {
  const d = typeof design === 'string' ? decodeDesign(design) : design;
  return { ...structuredClone(DEFAULT_STATE), ...structuredClone(d) };
}

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { isLink, formatViews, controlsHidden } from '../js/ui.js';

test('isLink tells links from search words', () => {
  for (const s of ['https://youtu.be/jNQXAC9IVRw', 'youtube.com/watch?v=jNQXAC9IVRw', 'www.youtube.com/playlist?list=PL1', 'm.youtube.com/shorts/abc', 'http://example.com']) {
    assert.ok(isLink(s), s);
  }
  for (const s of ['katzen video', 'jNQXAC9IVRw', 'youtube', 'was ist youtube.com eigentlich']) {
    assert.ok(!isLink(s), s);
  }
});

test('formatViews is short and German', () => {
  assert.equal(formatViews(null), '');
  assert.equal(formatViews(950), '950 Aufrufe');
  assert.equal(formatViews(1), '1 Aufruf');
  assert.equal(formatViews(12_300), '12.300 Aufrufe');
  assert.equal(formatViews(3_262_095), '3,3 Mio. Aufrufe');
  assert.equal(formatViews(2_000_000_000), '2 Mrd. Aufrufe');
});

test('controls hide only while playing and idle', () => {
  const base = { playing: true, idleMs: 3000, menuOpen: false, dragging: false, pointerInside: false };
  assert.equal(controlsHidden(base), true);
  assert.equal(controlsHidden({ ...base, idleMs: 1000 }), false);
  assert.equal(controlsHidden({ ...base, playing: false }), false);
  assert.equal(controlsHidden({ ...base, menuOpen: true }), false);
  assert.equal(controlsHidden({ ...base, dragging: true }), false);
  assert.equal(controlsHidden({ ...base, pointerOverControls: true }), false);
});

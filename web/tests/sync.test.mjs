import { test } from 'node:test';
import assert from 'node:assert/strict';
import { estimateOffset, expectedPosition, driftAction, formatTime, decideSync } from '../js/sync.js';

test('estimateOffset uses the low-RTT samples', () => {
  const s = { c0: 0, s: 105, c1: 10 };
  assert.equal(estimateOffset([s, s, s, { c0: 0, s: 500, c1: 400 }]), 100);
  assert.equal(estimateOffset([]), 0);
});

test('expectedPosition', () => {
  const pb = { playing: true, position: 10, updated_at: 100, duration: 60 };
  assert.equal(expectedPosition(pb, 105), 15);
  assert.equal(expectedPosition(pb, 200), 60);
  assert.equal(expectedPosition({ ...pb, playing: false }, 105), 10);
  assert.equal(expectedPosition({ ...pb, duration: 0 }, 200), 110);
});

test('driftAction thresholds', () => {
  assert.deepEqual(driftAction(0.1), { kind: 'none' });
  assert.deepEqual(driftAction(-0.19), { kind: 'none' });
  assert.deepEqual(driftAction(0.5), { kind: 'rate', rate: 0.95 });
  assert.deepEqual(driftAction(-0.5), { kind: 'rate', rate: 1.05 });
  assert.deepEqual(driftAction(1.5), { kind: 'seek' });
  assert.deepEqual(driftAction(-1.5), { kind: 'seek' });
});

test('formatTime', () => {
  assert.equal(formatTime(754), '12:34');
  assert.equal(formatTime(3661), '1:01:01');
  assert.equal(formatTime(0), '0:00');
  assert.equal(formatTime(NaN), '0:00');
});

test('decideSync leaves a buffering or seeking player alone', () => {
  const base = { playing: true, buffering: false, seeking: false, drift: 2, rate: 1, msSinceSeek: 10000, lead: 0.5 };
  assert.deepEqual(decideSync({ ...base, buffering: true }), { kind: 'hold' });
  assert.deepEqual(decideSync({ ...base, seeking: true }), { kind: 'hold' });
});

test('decideSync while playing', () => {
  const base = { playing: true, buffering: false, seeking: false, rate: 1, msSinceSeek: 10000, lead: 0.5 };
  assert.deepEqual(decideSync({ ...base, drift: 0.1 }), { kind: 'rate', rate: 1 });
  assert.deepEqual(decideSync({ ...base, drift: 0.5 }), { kind: 'rate', rate: 0.95 });
  assert.deepEqual(decideSync({ ...base, drift: -0.5 }), { kind: 'rate', rate: 1.05 });
  // keeps correcting until the gap is closed
  assert.deepEqual(decideSync({ ...base, drift: 0.1, rate: 0.95 }), { kind: 'rate', rate: 0.95 });
  assert.deepEqual(decideSync({ ...base, drift: 0.03, rate: 0.95 }), { kind: 'rate', rate: 1 });
  assert.deepEqual(decideSync({ ...base, drift: -0.1, rate: 0.95 }), { kind: 'rate', rate: 1 });
  // far off: seek ahead by the measured seek latency, but not again right after a seek
  assert.deepEqual(decideSync({ ...base, drift: -2 }), { kind: 'seek', lead: 0.5 });
  assert.deepEqual(decideSync({ ...base, drift: -2, msSinceSeek: 1000 }), { kind: 'hold' });
});

test('decideSync while paused', () => {
  const base = { playing: false, buffering: false, seeking: false, rate: 1, msSinceSeek: 10000, lead: 0.5 };
  assert.deepEqual(decideSync({ ...base, drift: 0.1 }), { kind: 'rate', rate: 1 });
  assert.deepEqual(decideSync({ ...base, drift: 0.4 }), { kind: 'seek', lead: 0 });
  assert.deepEqual(decideSync({ ...base, drift: 0.4, buffering: true }), { kind: 'seek', lead: 0 });
});

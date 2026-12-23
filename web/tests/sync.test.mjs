import { test } from 'node:test';
import assert from 'node:assert/strict';
import { estimateOffset, expectedPosition, driftAction, formatTime, decideSync, seekBackoff, nextLead, SyncController } from '../js/sync.js';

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
  // a wider gap closes twice as fast
  assert.deepEqual(driftAction(0.8), { kind: 'rate', rate: 0.9 });
  assert.deepEqual(driftAction(-0.8), { kind: 'rate', rate: 1.1 });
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
  const base = { playing: true, buffering: false, seeking: false, drift: 2, rate: 1, msSinceSettle: 10000, backoffMs: 3000, lead: 0.5 };
  assert.deepEqual(decideSync({ ...base, buffering: true }), { kind: 'hold' });
  assert.deepEqual(decideSync({ ...base, seeking: true }), { kind: 'hold' });
});

test('decideSync while playing', () => {
  const base = { playing: true, buffering: false, seeking: false, rate: 1, msSinceSettle: 10000, backoffMs: 3000, lead: 0.5 };
  assert.deepEqual(decideSync({ ...base, drift: 0.1 }), { kind: 'rate', rate: 1 });
  assert.deepEqual(decideSync({ ...base, drift: 0.5 }), { kind: 'rate', rate: 0.95 });
  assert.deepEqual(decideSync({ ...base, drift: -0.5 }), { kind: 'rate', rate: 1.05 });
  // keeps correcting until the gap is closed
  assert.deepEqual(decideSync({ ...base, drift: 0.1, rate: 0.95 }), { kind: 'rate', rate: 0.95 });
  assert.deepEqual(decideSync({ ...base, drift: -0.4, rate: 1.1 }), { kind: 'rate', rate: 1.1 });
  assert.deepEqual(decideSync({ ...base, drift: -0.8, rate: 1.05 }), { kind: 'rate', rate: 1.1 });
  assert.deepEqual(decideSync({ ...base, drift: 0.03, rate: 0.95 }), { kind: 'rate', rate: 1 });
  assert.deepEqual(decideSync({ ...base, drift: -0.1, rate: 0.95 }), { kind: 'rate', rate: 1 });
  // far off: seek ahead by the measured seek latency, but not again right after a seek
  assert.deepEqual(decideSync({ ...base, drift: -2 }), { kind: 'seek', lead: 0.5 });
  // right after a catch-up seek: moderate drift is closed by rate, large drift waits for the backoff
  assert.deepEqual(decideSync({ ...base, drift: -2, msSinceSettle: 1000 }), { kind: 'rate', rate: 1.1 });
  assert.deepEqual(decideSync({ ...base, drift: 2, msSinceSettle: 1000 }), { kind: 'rate', rate: 0.9 });
  assert.deepEqual(decideSync({ ...base, drift: -5, msSinceSettle: 1000 }), { kind: 'hold' });
  assert.deepEqual(decideSync({ ...base, drift: -5, msSinceSettle: 5000, backoffMs: 12000 }), { kind: 'hold' });
  // a target that is already buffered is cheap to seek to, backoff or not
  assert.deepEqual(decideSync({ ...base, drift: -5, msSinceSettle: 1000, targetBuffered: true }), { kind: 'seek', lead: 0.5 });
});

test('decideSync while paused', () => {
  const base = { playing: false, buffering: false, seeking: false, rate: 1, msSinceSettle: 10000, backoffMs: 3000, lead: 0.5 };
  assert.deepEqual(decideSync({ ...base, drift: 0.1 }), { kind: 'rate', rate: 1 });
  assert.deepEqual(decideSync({ ...base, drift: 0.4 }), { kind: 'seek', lead: 0 });
  assert.deepEqual(decideSync({ ...base, drift: 0.4, buffering: true }), { kind: 'seek', lead: 0 });
});

test('seekBackoff doubles up to 30 s; nextLead rises at once, falls smoothly, at most 8 s', () => {
  assert.deepEqual([0, 1, 2, 3, 4, 9].map(seekBackoff), [3000, 6000, 12000, 24000, 30000, 30000]);
  // landing a little ahead is closed by playing slower, landing behind costs another download
  assert.equal(nextLead(0.5, 4.5), 4.5);
  assert.equal(nextLead(4.5, 0.5), 2.5);
  assert.equal(nextLead(6, 20), 8);
  assert.equal(nextLead(1, -3), 0.5);
});

/**
 * A crude media element on a slow connection: a seek outside the buffer freezes playback for `latency` seconds,
 * then plays from the seek target while the buffer grows at 1.5x real time. The room plays from 0 at 1x.
 * (The previous drift loop needed 30-45 seeks here and never caught up.)
 */
function simulate(latency, seconds = 180, stallAt = null) {
  const sync = new SyncController();
  const m = { pos: 0, rate: 1, frozenUntil: latency, bufStart: 0, bufEnd: 0 };
  let seeks = 0;
  let maxBehindAfter60 = 0;
  let seeksAfterStall = 0;
  for (let t = 0; t <= seconds; t += 0.5) {
    // a decoder hiccup with a full buffer: playback stops for 4 s, nothing is downloaded again
    if (t === stallAt) m.frozenUntil = t + 4;
    const buffering = t < m.frozenUntil;
    if (!buffering) {
      m.pos += 0.5 * m.rate;
      // downloads at 1.5x real time, up to 30 s ahead
      m.bufEnd = Math.min(Math.max(m.bufEnd, m.pos) + 0.5 * 1.5, m.pos + 30);
    }
    const drift = m.pos - t;
    if (t > 60 && (stallAt === null || t < stallAt)) maxBehindAfter60 = Math.max(maxBehindAfter60, Math.abs(drift));
    const d = sync.tick({
      now: t * 1000, playing: true, paused: false, buffering, seeking: false, drift, rate: m.rate, position: m.pos,
      isBuffered: (x) => x >= m.bufStart && x <= m.bufEnd,
    });
    if (d.kind === 'rate') m.rate = d.rate;
    if (d.kind === 'seek') {
      seeks++;
      if (stallAt !== null && t >= stallAt) seeksAfterStall++;
      const target = t + d.lead;
      sync.seeked(t * 1000, d, true);
      m.rate = 1;
      if (target >= m.bufStart && target <= m.bufEnd) { m.pos = target; m.frozenUntil = t + 0.2; } else {
        m.pos = target; m.bufStart = target; m.bufEnd = target; m.frozenUntil = t + latency;
      }
    }
  }
  return { seeks, maxBehindAfter60, seeksAfterStall, drift: m.pos - seconds, lead: sync.lead };
}

for (const latency of [1, 4, 6]) {
  test(`a ${latency} s seek latency converges without a seek loop`, () => {
    const r = simulate(latency);
    assert.ok(r.seeks <= 2, `seeks: ${r.seeks}`);
    assert.ok(r.maxBehindAfter60 < 0.5, `drift after a minute: ${r.maxBehindAfter60}`);
  });
}

test('a short stall with a full buffer costs one cheap seek, not a chain of overshoots', () => {
  const r = simulate(6, 180, 120);
  assert.ok(r.seeksAfterStall <= 1, `seeks after the stall: ${r.seeksAfterStall}`);
  assert.ok(Math.abs(r.drift) < 0.5, `drift at the end: ${r.drift}`);
  assert.ok(r.lead >= 4, `the network lead stays: ${r.lead}`);
});

test('a room command while buffering or seeking jumps at once: the old download is useless', () => {
  const s = new SyncController();
  s.catchUps = 4;
  s.settledAt = 0;
  s.seeked(500, { kind: 'seek', lead: 0.5 }, true);
  const base = { playing: true, paused: false, rate: 1, drift: -60 };
  const d = s.tick({ ...base, now: 1000, buffering: true, seeking: true, immediate: true });
  assert.deepEqual(d, { kind: 'seek', lead: 0, command: true });
  s.seeked(1000, d, true);
  assert.equal(s.catchUps, 0);
  // the drift loop itself still leaves a buffering player alone
  assert.deepEqual(s.tick({ ...base, now: 1500, buffering: true, seeking: false }), { kind: 'hold' });
});

test('a seek that spans a freeze or a reconnect is not measured', () => {
  const s = new SyncController();
  s.seeked(0, { kind: 'seek', lead: 0.5 }, true);
  s.invalidate();
  s.tick({ now: 12000, playing: true, paused: false, buffering: false, seeking: false, drift: 0, rate: 1 });
  assert.equal(s.lead, 0.5);
});

test('SyncController measures the lead only for visible, playing seeks and resets after commands', () => {
  const s = new SyncController();
  s.seeked(0, { kind: 'seek', lead: 0.5 }, true);
  assert.deepEqual(s.tick({ now: 1000, playing: true, paused: false, buffering: true, seeking: false, drift: -3, rate: 1 }), { kind: 'hold' });
  s.tick({ now: 4000, playing: true, paused: false, buffering: false, seeking: false, drift: -0.1, rate: 1 });
  assert.equal(s.lead, nextLead(0.5, 4));
  assert.equal(s.catchUps, 1);
  s.seeked(5000, { kind: 'seek', lead: s.lead }, true);
  s.tick({ now: 6000, playing: true, paused: false, buffering: true, seeking: false, drift: -1, rate: 1, hidden: true });
  const before = s.lead;
  s.tick({ now: 30000, playing: true, paused: false, buffering: false, seeking: false, drift: 0, rate: 1 });
  assert.equal(s.lead, before, 'hidden in between: no measurement');
  s.seeked(31000, { kind: 'seek', lead: 0, command: true }, true);
  assert.equal(s.catchUps, 0);
});

test('without rate corrections (Safari stutters on every rate change) small drift is left alone, larger drift seeks', () => {
  const base = { playing: true, buffering: false, seeking: false, rate: 1, msSinceSettle: 10000, backoffMs: 3000, lead: 0.5, rateOk: false };
  assert.deepEqual(decideSync({ ...base, drift: 0.3 }), { kind: 'rate', rate: 1 });
  assert.deepEqual(decideSync({ ...base, drift: -0.45 }), { kind: 'rate', rate: 1 });
  assert.deepEqual(decideSync({ ...base, drift: -0.7 }), { kind: 'seek', lead: 0.5 });
  assert.deepEqual(decideSync({ ...base, drift: 0.7 }), { kind: 'seek', lead: 0.5 });
  // during the backoff it waits instead of playing faster
  assert.deepEqual(decideSync({ ...base, drift: -2, msSinceSettle: 1000 }), { kind: 'hold' });
});

test('SyncController without rate corrections never asks for another rate', () => {
  const s = new SyncController({ rateOk: false });
  for (const drift of [0.1, 0.3, -0.4, 0.45, -0.2]) {
    const d = s.tick({ now: 20000, playing: true, paused: false, buffering: false, seeking: false, drift, rate: 1 });
    assert.ok(d.kind !== 'rate' || d.rate === 1, JSON.stringify(d));
  }
});

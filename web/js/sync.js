// Pure helpers for clock sync and drift correction (tested with node --test).

/**
 * Offset between server and client clock (server − client, seconds).
 * Samples: {c0: client send time, s: server time, c1: client receive time}.
 * Uses the median over the half of the samples with the lowest round-trip time.
 */
export function estimateOffset(samples) {
  if (!samples.length) return 0;
  const sorted = [...samples].sort((a, b) => (a.c1 - a.c0) - (b.c1 - b.c0));
  const best = sorted.slice(0, Math.max(1, Math.ceil(sorted.length / 2)));
  const offsets = best.map((x) => x.s - (x.c0 + x.c1) / 2).sort((a, b) => a - b);
  const mid = Math.floor(offsets.length / 2);
  return offsets.length % 2 ? offsets[mid] : (offsets[mid - 1] + offsets[mid]) / 2;
}

/** Where the room should be right now (server clock), clamped to the duration. */
export function expectedPosition(pb, serverNow) {
  let pos = pb.position;
  if (pb.playing) pos += Math.max(0, serverNow - pb.updated_at);
  if (pb.duration > 0) pos = Math.min(pos, pb.duration);
  return Math.max(0, pos);
}

/** drift = local − expected (seconds). Ahead → slow down, behind → speed up, far off → seek. */
export function driftAction(drift) {
  const a = Math.abs(drift);
  if (a < 0.2) return { kind: 'none' };
  if (a <= 1.0) return { kind: 'rate', rate: drift > 0 ? 0.95 : 1.05 };
  return { kind: 'seek' };
}

export function formatTime(sec) {
  const s = Number.isFinite(sec) ? Math.max(0, Math.round(sec)) : 0;
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = String(s % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${r}` : `${m}:${r}`;
}

/**
 * What the drift loop should do now.
 * drift = local − expected (s); rate = current correction rate; lead = seconds to seek ahead (seek latency).
 * Returns {kind:'hold'} (touch nothing), {kind:'rate', rate} or {kind:'seek', lead}.
 */
export function decideSync({ playing, buffering, seeking, drift, rate, msSinceSeek, lead }) {
  if (seeking) return { kind: 'hold' };
  if (!playing) return Math.abs(drift) > 0.25 ? { kind: 'seek', lead: 0 } : { kind: 'rate', rate: 1 };
  // a buffering player catches up by itself; seeking again would only restart the download
  if (buffering) return { kind: 'hold' };
  const a = driftAction(drift);
  if (a.kind === 'seek') return msSinceSeek < 3000 ? { kind: 'hold' } : { kind: 'seek', lead };
  if (a.kind === 'rate') return a;
  const correcting = rate !== 1 && Math.abs(drift) > 0.05 && Math.sign(drift) === (rate < 1 ? 1 : -1);
  return { kind: 'rate', rate: correcting ? rate : 1 };
}

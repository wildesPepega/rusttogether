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
  if (a <= 0.5) return { kind: 'rate', rate: drift > 0 ? 0.95 : 1.05 };
  if (a <= 1.0) return { kind: 'rate', rate: drift > 0 ? 0.9 : 1.1 };
  return { kind: 'seek' };
}

export function formatTime(sec) {
  const s = Number.isFinite(sec) ? Math.max(0, Math.round(sec)) : 0;
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = String(s % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${r}` : `${m}:${r}`;
}

/** Wait before the next catch-up seek: 3 s, doubling with every catch-up seek in a row, at most 30 s. */
export function seekBackoff(catchUpsInARow) {
  return Math.min(30000, 3000 * 2 ** Math.max(0, catchUpsInARow));
}

/**
 * Seek latency estimate (s), 0 to 8 s: a longer measurement counts at once (landing a little ahead is closed
 * by playing slower, landing behind costs another download), a shorter one only half (one lucky seek should
 * not make the next one miss).
 */
export function nextLead(old, measured) {
  const m = Math.max(0, measured);
  return Math.min(8, m >= old ? m : (old + m) / 2);
}

/**
 * What the drift loop should do now.
 * drift = local − expected (s); rate = current correction rate; lead = seconds to seek ahead (seek latency);
 * msSinceSettle = since the last seek finished; backoffMs = how long to wait before another catch-up seek;
 * targetBuffered = the seek target is already downloaded (cheap seek);
 * rateOk = false where changing the speed is audible (Safari): no rate corrections, a wider tolerance instead.
 * Returns {kind:'hold'} (touch nothing), {kind:'rate', rate} or {kind:'seek', lead}.
 */
export function decideSync({ playing, buffering, seeking, drift, rate, msSinceSettle, backoffMs = 3000, lead, targetBuffered = false, rateOk = true }) {
  if (seeking) return { kind: 'hold' };
  if (!playing) return Math.abs(drift) > 0.25 ? { kind: 'seek', lead: 0 } : { kind: 'rate', rate: 1 };
  // a buffering player catches up by itself; seeking again would only restart the download
  if (buffering) return { kind: 'hold' };
  const a = rateOk ? driftAction(drift) : Math.abs(drift) > SAFARI_TOLERANCE ? { kind: 'seek' } : { kind: 'none' };
  if (a.kind === 'seek') {
    if (targetBuffered || msSinceSettle >= backoffMs) return { kind: 'seek', lead };
    // too soon for another download: close moderate gaps by playing faster or slower
    if (rateOk && Math.abs(drift) <= 3) return { kind: 'rate', rate: drift > 0 ? 0.9 : 1.1 };
    return { kind: 'hold' };
  }
  if (!rateOk) return { kind: 'rate', rate: 1 };
  // a running correction goes on, or gets stronger when the gap is wide
  if (a.kind === 'rate') return Math.sign(1 - rate) === Math.sign(drift) && Math.abs(1 - rate) > Math.abs(1 - a.rate) ? { kind: 'rate', rate } : a;
  const correcting = rate !== 1 && Math.abs(drift) > 0.05 && Math.sign(drift) === (rate < 1 ? 1 : -1);
  return { kind: 'rate', rate: correcting ? rate : 1 };
}

/** Without rate corrections, drift up to this many seconds is tolerated. */
const SAFARI_TOLERANCE = 0.5;

/** Seeking to a position that is already downloaded takes this long (s). */
const BUFFERED_LEAD = 0.2;

/**
 * Seek bookkeeping around decideSync: waits until a seek has really resumed playback, measures how long that
 * took (only for visible, playing seeks that had to download), and backs off when catch-up seeks keep missing.
 */
export class SyncController {
  /** rateOk: false where speed changes are audible (Safari): only seeks, never another playback rate. */
  constructor({ rateOk = true } = {}) {
    this.rateOk = rateOk;
    this.lead = 0.5;
    this.pending = null;
    this.settledAt = -Infinity;
    this.catchUps = 0;
    this.stableSince = null;
    /** A room command arrived while the player could not seek: land on it as soon as it can. */
    this.urgent = false;
  }

  /**
   * Book a seek the page just made for decision d (from tick, or {kind:'seek', lead, command:true} for a
   * room command). Room commands reset the backoff, seeks inside the buffer neither count nor get measured.
   */
  seeked(now, d, playing) {
    if (d.command) {
      this.catchUps = 0;
      this.urgent = false;
    } else if (!d.buffered) {
      this.catchUps++;
    }
    this.pending = { at: now, playing, measure: !d.buffered };
    this.stableSince = null;
  }

  /** The page was frozen, hidden or reconnected: the running seek says nothing about the network. */
  invalidate() {
    if (this.pending) this.pending.measure = false;
  }

  /**
   * o: {now (ms), playing (room), paused, buffering, seeking, drift, rate, position?, isBuffered?(t), hidden?,
   * immediate? (a room command just changed the position)}
   */
  tick(o) {
    const { now } = o;
    if (o.immediate) {
      this.catchUps = 0;
      this.urgent = true;
      this.invalidate();
    }
    if (this.pending && !this.urgent) {
      if (o.hidden) this.pending.measure = false;
      const resumed = !o.seeking && !o.buffering && (!o.playing || !o.paused);
      const stuck = now - this.pending.at > 20000;
      if (resumed && !stuck && this.pending.measure && this.pending.playing && o.playing) {
        this.lead = nextLead(this.lead, (now - this.pending.at) / 1000);
      }
      if (resumed || stuck) {
        this.settledAt = now;
        this.pending = null;
      } else {
        return { kind: 'hold' };
      }
    }
    const base = { playing: o.playing, buffering: o.buffering, seeking: o.seeking, drift: o.drift, rate: o.rate, rateOk: this.rateOk };
    if (this.urgent) {
      // a room command moved the position: whatever is downloading now is no longer needed
      const d = decideSync({ ...base, buffering: false, seeking: false, msSinceSettle: Infinity, backoffMs: 0, lead: 0 });
      if (d.kind === 'seek') return { kind: 'seek', lead: 0, command: true };
      if (d.kind === 'rate') this.urgent = false;
      return d;
    }
    if (o.playing && !o.buffering && Math.abs(o.drift) < 0.25) {
      if (this.stableSince === null) this.stableSince = now;
      if (now - this.stableSince >= 10000) this.catchUps = 0;
    } else if (o.playing) {
      this.stableSince = null;
    }
    const lead = o.playing ? BUFFERED_LEAD : 0;
    const buffered = typeof o.position === 'number' && !!o.isBuffered && o.isBuffered(o.position - o.drift + lead);
    const d = decideSync({
      ...base,
      msSinceSettle: now - this.settledAt,
      backoffMs: seekBackoff(this.catchUps - 1),
      lead: buffered ? lead : this.lead,
      targetBuffered: buffered,
    });
    return d.kind === 'seek' && buffered ? { ...d, buffered: true } : d;
  }
}

// Small pure helpers for the room page.

/** True for anything that should be added as a link instead of searched for. */
export function isLink(text) {
  const s = text.trim();
  if (!s || /\s/.test(s)) return false;
  return /^https?:\/\//i.test(s) || /^((www|m|music)\.)?(youtube\.com|youtu\.be)\//i.test(s);
}

/** "3,3 Mio. Aufrufe" */
export function formatViews(n) {
  if (n == null) return '';
  if (n === 1) return '1 Aufruf';
  const de = (x, d) => x.toLocaleString('de-DE', { maximumFractionDigits: d });
  if (n < 1e6) return `${de(n, 0)} Aufrufe`;
  if (n < 1e9) return `${de(n / 1e6, 1)} Mio. Aufrufe`;
  return `${de(n / 1e9, 1)} Mrd. Aufrufe`;
}

export const CONTROLS_IDLE_MS = 2500;

/** Player controls fade out while a video plays and nobody touches the player. */
export function controlsHidden({ playing, idleMs, menuOpen, dragging, pointerOverControls }) {
  return !!playing && idleMs >= CONTROLS_IDLE_MS && !menuOpen && !dragging && !pointerOverControls;
}

/**
 * Where the preview for time `t` sits in a storyboard: sheet number and pixel offset of its tile.
 * Times outside the video snap to the first or last tile.
 */
export function storyboardTile(sb, t) {
  const perSheet = sb.rows * sb.columns;
  const last = sb.sheets * perSheet - 1;
  const i = Math.min(last, Math.max(0, Math.floor(t / sb.interval)));
  const j = i % perSheet;
  return { sheet: Math.floor(i / perSheet), x: (j % sb.columns) * sb.width, y: Math.floor(j / sb.columns) * sb.height };
}

/** The chapter that contains `t` (the last one includes its end), or null. */
export function chapterAt(chapters, t) {
  const n = chapters.length;
  return chapters.find((c, i) => t >= c.start && (t < c.end || (i === n - 1 && t <= c.end))) || null;
}

function names(list) {
  if (list.length <= 3) return list.length === 1 ? list[0] : `${list.slice(0, -1).join(', ')} und ${list[list.length - 1]}`;
  return `${list.slice(0, 3).join(', ')} und ${list.length - 3} weitere`;
}

/**
 * Who everyone is waiting for, leaving out yourself. Before the start that is everyone still
 * loading or buffering; while playing only buffering counts (loading means someone just joined).
 */
export function waitingText(members, you, playing) {
  const slow = members.filter((m) => m.id !== you && (m.state === 'buffering' || (!playing && m.state === 'loading')));
  if (!slow.length) return '';
  const who = names(slow.map((m) => m.name));
  if (!playing) return `Warte auf ${who}…`;
  return `${who} ${slow.length === 1 ? 'puffert' : 'puffern'} gerade`;
}

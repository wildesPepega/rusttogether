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

/** FNV-1a over the normalized name: the same name always gets the same picture. */
function nameHash(name) {
  let h = 0x811c9dc5;
  for (const ch of String(name).trim().toLowerCase()) {
    h ^= ch.codePointAt(0);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h;
}

const AVATAR_COLORS = ['#cfe9e2', '#ffd2bd', '#f6d3d1', '#d9f7bd', '#e3dcf5', '#fff1b8', '#cfe6f7'];
const AVATAR_EYES = [
  '<circle cx="24" cy="29" r="3.6"/><circle cx="40" cy="29" r="3.6"/>',
  '<path d="M19.5 30.5q4.5-6 9 0M35.5 30.5q4.5-6 9 0" fill="none" stroke-width="3" stroke-linecap="round"/>',
  '<circle cx="24" cy="29" r="3.6"/><path d="M35.5 29.5h9" fill="none" stroke-width="3" stroke-linecap="round"/>',
];
const AVATAR_MOUTHS = [
  '<path d="M24 38q8 8 16 0" fill="none" stroke-width="3" stroke-linecap="round"/>',
  '<path d="M23 37h18q-1 10-9 10t-9-10z" stroke-width="2.5" stroke-linejoin="round" fill="#3a1f12"/>',
  '<path d="M25 39q3.5 4 7 0q3.5 4 7 0" fill="none" stroke-width="3" stroke-linecap="round"/>',
  '<ellipse cx="32" cy="41" rx="3.5" ry="4.2"/>',
];

/** A friendly sticker face for people without a Discord picture, as a data URL. The name is not part of it. */
export function guestAvatar(name) {
  const h = nameHash(name);
  const color = AVATAR_COLORS[h % AVATAR_COLORS.length];
  const eyes = AVATAR_EYES[(h >>> 4) % AVATAR_EYES.length];
  const mouth = AVATAR_MOUTHS[(h >>> 8) % AVATAR_MOUTHS.length];
  const tilt = ((h >>> 12) % 13) - 6;
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">'
    + `<circle cx="32" cy="32" r="30" fill="${color}"/>`
    + `<g transform="rotate(${tilt} 32 32)" fill="#3a1f12" stroke="#3a1f12">`
    + '<circle cx="17" cy="38" r="4" fill="#f4954a" stroke="none" opacity=".45"/>'
    + '<circle cx="47" cy="38" r="4" fill="#f4954a" stroke="none" opacity=".45"/>'
    + eyes + mouth + '</g></svg>';
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

/** Keep outstanding lookups separate from videos confirmed in the room queue. */
export class SearchQueue {
  pending = new Set();
  queued = new Set();

  update(entries) {
    this.queued = new Set(entries.map((entry) => entry.video));
    for (const video of this.queued) this.pending.delete(video);
  }

  has(video) {
    return this.pending.has(video) || this.queued.has(video);
  }
}

/** Remembers keys, so only new list items get an entrance animation on re-render. */
export class Seen {
  constructor() { this.keys = new Set(); }

  fresh(key) {
    const k = String(key);
    if (this.keys.has(k)) return false;
    this.keys.add(k);
    return true;
  }
}

/** The logo in two colors: "rust" + "together", or a custom name with its last word in the second color. */
export function brandParts(name) {
  const n = (name || '').trim();
  if (!n || n === 'rusttogether') return ['rust', 'together'];
  const cut = n.lastIndexOf(' ');
  return cut < 0 ? [n, ''] : [n.slice(0, cut + 1), n.slice(cut + 1)];
}

/** Only the three application views use client-side navigation. */
export function routeFor(url, base) {
  if (url.origin !== base.origin || !url.pathname.startsWith(base.pathname)) return null;
  const path = url.pathname.slice(base.pathname.length);
  if (!path) return 'dashboard';
  if (path === 'admin') return 'admin';
  if (path === 'setup') return 'setup';
  return /^r\/[A-Za-z0-9_-]+$/.test(path) ? 'room' : null;
}

/** Width / height for the player box, so that the video has no bars. 16:9 until the size is known. */
export function videoRatio(width, height) {
  if (!(width > 0 && height > 0)) return 16 / 9;
  return Math.min(3, Math.max(0.42, width / height));
}

/** Seconds until a failed video is tried again without a click: 5, 10, 20, 40, then every 60. */
export function retryDelay(failures) {
  return Math.min(60, 5 * 2 ** Math.max(0, failures - 1));
}

/**
 * Runs `render`, which rebuilds `root`, and puts typed text, focus and cursor back into the
 * inputs marked with data-keep.
 */
export function keepInputs(root, render) {
  const kept = [...root.querySelectorAll('input[data-keep]')].map((i) => ({
    key: i.dataset.keep, value: i.value, focus: i === document.activeElement, start: i.selectionStart, end: i.selectionEnd,
  }));
  render();
  const now = new Map([...root.querySelectorAll('input[data-keep]')].map((i) => [i.dataset.keep, i]));
  for (const k of kept) {
    const input = now.get(k.key);
    if (!input) continue;
    if (!input.readOnly) input.value = k.value;
    if (k.focus) {
      input.focus({ preventScroll: true });
      input.setSelectionRange(k.start, k.end);
    }
  }
}

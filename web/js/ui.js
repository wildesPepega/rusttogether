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

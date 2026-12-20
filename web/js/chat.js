// Chat helpers: 7TV emotes in messages, Tab completion and stable name colours.

/**
 * Splits a message into text and emote parts. Emotes are whole words that match an emote name
 * exactly (case-sensitive, like on Twitch). `emotes` is a Map name -> {id, zw}.
 */
export function tokenize(text, emotes) {
  const out = [];
  for (const piece of text.split(/(\s+)/)) {
    if (!piece) continue;
    const e = /\s/.test(piece) ? null : emotes.get(piece);
    if (e) {
      out.push({ t: 'emote', name: piece, id: e.id, zw: !!e.zw });
    } else if (out.length && out[out.length - 1].t === 'text') {
      out[out.length - 1].v += piece;
    } else {
      out.push({ t: 'text', v: piece });
    }
  }
  return out;
}

/**
 * Puts zero-width emotes (7TV overlays) on top of the emote before them, as people type it:
 * "Pog SteerR" becomes one stack and the space between disappears. Without an emote before
 * it, a zero-width emote stays a plain emote.
 */
export function stackZeroWidth(parts) {
  const out = [];
  for (const part of parts) {
    const last = out[out.length - 1];
    const gap = last && last.t === 'text' && !last.v.trim();
    const target = gap ? out[out.length - 2] : last;
    if (part.t === 'emote' && part.zw && target && (target.t === 'emote' || target.t === 'stack')) {
      if (gap) out.pop();
      out.pop();
      out.push(target.t === 'stack' ? target : { t: 'stack', base: target, over: [] });
      out[out.length - 1].over.push(part);
    } else {
      out.push(part);
    }
  }
  return out;
}

/** The `index`-th emote name starting with `prefix` (ignoring case), shortest first; cycles. */
export function completeEmote(prefix, names, index) {
  if (!prefix) return null;
  const p = prefix.toLowerCase();
  const hits = names.filter((n) => n.toLowerCase().startsWith(p))
    .sort((a, b) => a.length - b.length || a.localeCompare(b));
  return hits.length ? hits[index % hits.length] : null;
}

/** Index 0..9 into the name colour palette, always the same for the same name. */
export function nameColor(name) {
  let h = 2166136261;
  for (const ch of name) {
    h ^= ch.codePointAt(0);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h % 10;
}

const TIME_RE = /(?<![\w:])(?:(\d{1,2}):)?(\d{1,2}):(\d{2})(?![\w:])/g;

/** Splits chat text into text and video times like `1:23` or `1:02:03` (clickable in the chat). */
export function splitTimes(text) {
  const out = [];
  let last = 0;
  for (const m of text.matchAll(TIME_RE)) {
    const [h, min, sec] = [Number(m[1] || 0), Number(m[2]), Number(m[3])];
    if (sec >= 60 || (m[1] !== undefined && (min >= 60 || m[2].length !== 2))) continue;
    if (m.index > last) out.push({ t: 'text', v: text.slice(last, m.index) });
    out.push({ t: 'time', v: m[0], sec: h * 3600 + min * 60 + sec });
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push({ t: 'text', v: text.slice(last) });
  return out;
}

function klipyFile(f) {
  if (!f || typeof f.url !== 'string' || !(f.width > 0) || !(f.height > 0)) return null;
  try {
    const u = new URL(f.url);
    if (u.protocol !== 'https:' || !(u.hostname === 'klipy.com' || u.hostname.endsWith('.klipy.com'))) return null;
  } catch { return null; }
  return { url: f.url, width: Math.round(f.width), height: Math.round(f.height) };
}

/**
 * KLIPY search/trending response -> items in KLIPY's order. Items without media (ads) are skipped.
 * `preview` is shown in the picker, `gif` is what goes into the chat.
 */
export function parseKlipy(res) {
  const page = res && res.data;
  const list = page && Array.isArray(page.data) ? page.data : [];
  const items = [];
  for (const it of list) {
    const file = it && it.file;
    if (!file || typeof it.slug !== 'string') continue;
    const preview = klipyFile(file.sm?.webp) || klipyFile(file.sm?.gif) || klipyFile(file.xs?.gif);
    const gif = klipyFile(file.md?.gif) || klipyFile(file.sm?.gif) || klipyFile(file.hd?.gif);
    if (!preview || !gif) continue;
    items.push({ slug: it.slug, title: typeof it.title === 'string' ? it.title : '', preview, gif: { slug: it.slug, ...gif } });
  }
  return { items, hasNext: !!(page && page.has_next) };
}

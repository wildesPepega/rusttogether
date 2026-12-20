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

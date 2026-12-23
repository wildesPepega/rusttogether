// Jellyfin in the room: admins browse and search the server's libraries and add videos.
import { api, el } from './api.js';
import { formatTime } from './sync.js';
import { icon } from './icons.js';

const JF = /^jf-[0-9a-f]{32}(-a\d{1,3})?$/;

export function isJellyfin(video) {
  return JF.test(video || '');
}

/** A Jellyfin id without the room's audio track (YouTube ids unchanged). */
export function baseVideo(video) {
  return isJellyfin(video) ? video.replace(/-a\d{1,3}$/, '') : video;
}

/** The manifest: DASH for YouTube, HLS through the server for Jellyfin (`track`: the viewer's audio track). */
export function mediaUrl(video, { token, codecs, track }) {
  const q = new URLSearchParams({ t: token, v: codecs.v.join(','), a: codecs.a.join(',') });
  if (!isJellyfin(video)) return `media/${video}/manifest.mpd?${q}`;
  if (track != null) q.set('track', String(track));
  return `media/${video}/master.m3u8?${q}`;
}

/** Same rule as the server: German first, else the default track, else the first. */
export function defaultAudio(tracks) {
  const t = tracks.find((x) => ['ger', 'deu', 'de'].includes((x.lang || '').toLowerCase()))
    || tracks.find((x) => x.default) || tracks[0];
  return t ? t.index : null;
}

const KINDS = { series: 'Serie', season: 'Staffel', folder: 'Ordner' };

export function itemMeta(item) {
  return [KINDS[item.kind], item.year, item.duration ? formatTime(item.duration) : null].filter(Boolean).join(' · ');
}

/**
 * The Jellyfin part of the search panel.
 * show(...children) fills the panel, head(text, ...extra) makes its title row,
 * add(id) puts a video into the queue, queued(id) says whether it is already there.
 */
export function jellyfinBrowser({ show, head, add, queued }) {
  let path = [];
  let seq = 0;

  // items without a picture keep an empty frame
  const poster = (item) => {
    const img = el('img', { class: 'thumb poster', loading: 'lazy', alt: '', src: item.poster });
    img.addEventListener('error', () => img.replaceWith(el('div', { class: 'thumb poster' })), { once: true });
    return img;
  };

  function addButton(item) {
    const done = queued(item.id);
    const btn = el('button', { type: 'button', class: 'small accent', dataset: { video: item.id }, disabled: done },
      icon(done ? 'check' : 'plus'), done ? 'Eingereiht' : 'Einreihen');
    btn.addEventListener('click', async () => {
      if (!path.audioPerViewer) {
        btn.disabled = true;
        try {
          const info = await api(`api/jellyfin/item/${item.id}`);
          if (info.audio.length > 1) {
            btn.replaceWith(trackPicker(item, info));
            return;
          }
        } catch { /* the server picks the track */ }
      }
      add(item.id);
    });
    return btn;
  }

  function trackPicker(item, info) {
    const select = el('select', { 'aria-label': 'Tonspur', class: 'track-select' },
      ...info.audio.map((t) => el('option', { value: String(t.index), selected: t.index === info.default_audio }, t.name || t.lang || `Spur ${t.index}`)));
    const ok = el('button', { type: 'button', class: 'small accent', dataset: { video: item.id } }, icon('plus'), 'Einreihen');
    ok.addEventListener('click', () => add(`${item.id}-a${select.value}`));
    return el('div', { class: 'row track-pick' }, select, ok);
  }

  function row(item) {
    if (item.playable) {
      return el('li', { class: 'hit' },
        poster(item),
        el('div', {}, el('div', { class: 'hit-title', title: item.title }, item.title), el('div', { class: 'muted small' }, itemMeta(item))),
        el('div', { class: 'row' }, addButton(item)));
    }
    const open = el('button', { type: 'button', class: 'hit folder', onclick: () => browse(item.id, item.title) },
      poster(item),
      el('div', {}, el('div', { class: 'hit-title', title: item.title }, item.title), el('div', { class: 'muted small' }, itemMeta(item))),
      el('span', { class: 'chev', 'aria-hidden': 'true' }, '›'));
    return el('li', {}, open);
  }

  function title() {
    return ['Jellyfin', ...path.map((p) => p.title)].join(' › ');
  }

  async function load(url, heading) {
    const mine = ++seq;
    const back = path.length
      ? el('button', { type: 'button', class: 'ghost round small', title: 'Zurück', 'aria-label': 'Zurück', onclick: up }, icon('arrow-left'))
      : null;
    show(head(heading, ...(back ? [back] : [])), el('div', { class: 'state' }, el('span', { class: 'spinner' }), 'Lädt…'));
    try {
      const res = await api(url);
      if (mine !== seq) return;
      path.audioPerViewer = res.audio_per_viewer;
      const items = res.items || [];
      show(head(heading, ...(back ? [back] : [])),
        items.length ? el('ul', {}, items.map(row)) : el('div', { class: 'state muted' }, 'Hier ist nichts.'),
        ...(res.more ? [el('p', { class: 'muted small state' }, 'Nicht alles wird angezeigt. Nutze die Suche.')] : []));
    } catch (e) {
      if (mine !== seq) return;
      show(head(heading, ...(back ? [back] : [])), el('div', { class: 'state error' }, icon('warning'), e.message));
    }
  }

  function browse(id, name) {
    if (id) path.push({ id, title: name });
    else path = [];
    return load(id ? `api/jellyfin/browse?parent=${encodeURIComponent(id)}` : 'api/jellyfin/browse', title());
  }

  function up() {
    path.pop();
    const last = path[path.length - 1];
    return load(last ? `api/jellyfin/browse?parent=${encodeURIComponent(last.id)}` : 'api/jellyfin/browse', title());
  }

  function search(q) {
    path = [];
    return load(`api/jellyfin/browse?q=${encodeURIComponent(q)}`, `Jellyfin: „${q}“`);
  }

  return { browse: () => browse(null), search };
}

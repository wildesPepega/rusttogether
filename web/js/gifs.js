// GIF picker for the chat. The browser asks KLIPY directly: KLIPY's terms forbid proxying
// and caching on our server, want "Search KLIPY" as placeholder and results in their order.
import { el, clear } from './api.js';
import { icon } from './icons.js';
import { parseKlipy } from './chat.js';
import { openPrivacy } from './privacy.js';

const API = 'https://api.klipy.com/api/v1';
const PER_PAGE = 24;

/** A random id just for KLIPY, not linked to the id the rooms know. */
function customerId() {
  let id = localStorage.getItem('rt_klipy_id');
  if (!id || !/^[A-Za-z0-9]{16,64}$/.test(id)) {
    const a = new Uint8Array(16);
    crypto.getRandomValues(a);
    id = [...a].map((x) => x.toString(16).padStart(2, '0')).join('');
    localStorage.setItem('rt_klipy_id', id);
  }
  return id;
}

export function buildGifPicker(key, onPick) {
  const base = `${API}/${encodeURIComponent(key)}`;
  const search = el('input', { type: 'search', placeholder: 'Search KLIPY', 'aria-label': 'Search KLIPY', autocomplete: 'off', maxlength: 100 });
  const grid = el('div', { class: 'gif-grid' });
  const more = el('button', { type: 'button', class: 'small hidden' }, 'Mehr laden');
  const picker = el('div', { class: 'picker gif-picker sheet hidden' },
    search, grid, more,
    el('p', { class: 'gif-credit muted tiny' }, 'Powered by KLIPY · ',
      el('button', { class: 'link', type: 'button', onclick: openPrivacy }, 'Datenschutz')));
  const ui = { picker, toggle, close, onOpen: null };
  let seq = 0;
  let page = 1;
  let query = '';
  let timer;

  async function load(reset) {
    const mine = ++seq;
    if (reset) { page = 1; clear(grid).append(el('p', { class: 'muted small' }, icon('spinner', 'spin'), ' Lädt…')); }
    const params = new URLSearchParams({ page: String(page), per_page: String(PER_PAGE), customer_id: customerId(), locale: 'de' });
    if (query) params.set('q', query);
    let res;
    try {
      const r = await fetch(`${base}/gifs/${query ? 'search' : 'trending'}?${params}`, { credentials: 'omit' });
      if (!r.ok) throw new Error(r.status === 429 ? 'Gerade zu viele GIF-Anfragen. Versuch es gleich nochmal.' : 'KLIPY antwortet gerade nicht.');
      res = parseKlipy(await r.json());
    } catch (e) {
      if (mine !== seq) return;
      clear(grid).append(el('p', { class: 'muted small' }, e instanceof TypeError ? 'KLIPY ist nicht erreichbar.' : e.message));
      more.classList.add('hidden');
      return;
    }
    if (mine !== seq) return;
    if (reset) clear(grid);
    for (const item of res.items) {
      grid.append(el('button', {
        type: 'button', title: item.title || 'GIF', 'aria-label': item.title || 'GIF',
        onclick: () => pick(item),
      }, el('img', { src: item.preview.url, width: item.preview.width, height: item.preview.height, alt: '', loading: 'lazy', referrerpolicy: 'no-referrer' })));
    }
    if (reset && !res.items.length) grid.append(el('p', { class: 'muted small' }, 'Keine GIFs gefunden.'));
    more.classList.toggle('hidden', !res.hasNext);
  }

  function pick(item) {
    onPick(item.gif);
    // KLIPY's share counter (ranks their results); failures do not matter
    fetch(`${base}/gifs/share/${encodeURIComponent(item.slug)}`, {
      method: 'POST', credentials: 'omit', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ customer_id: customerId(), q: query }),
    }).catch(() => {});
    close();
  }

  search.addEventListener('input', () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      const q = search.value.trim();
      if (q === query || (q.length === 1)) return;
      query = q;
      load(true);
    }, 500);
  });
  search.addEventListener('keydown', (ev) => { if (ev.key === 'Escape') close(); });
  more.addEventListener('click', () => { page++; load(false); });

  function toggle() {
    if (!picker.classList.contains('hidden')) { close(); return; }
    ui.onOpen?.();
    picker.classList.remove('hidden');
    if (!grid.children.length) load(true);
    search.focus();
  }

  function close() {
    picker.classList.add('hidden');
  }

  return ui;
}

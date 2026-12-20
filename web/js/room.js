import { api, el, clear, copyText, toast, initials } from './api.js';
import { estimateOffset, expectedPosition, formatTime, decideSync } from './sync.js';
import { Player, pickCodecs, CATEGORY_NAMES } from './player.js';

const BAN_MESSAGE = 'Du wurdest aus diesem Raum entfernt.';
const RECONNECT_DELAYS = [1, 2, 5, 10];
const ALL_CATEGORIES = Object.keys(CATEGORY_NAMES);
const STATE_LABELS = { loading: 'lädt', ready: 'bereit', playing: 'spielt', buffering: 'puffert' };

const app = document.getElementById('app');
const st = {
  token: location.pathname.split('/').filter(Boolean).pop(),
  me: null,
  roomName: '',
  ws: null,
  welcomed: false,
  everWelcomed: false,
  fatal: false,
  attempt: 0,
  you: null,
  owner: false,
  name: '',
  room: null,
  members: [],
  playback: null,
  current: null,
  queue: [],
  history: [],
  media: new Map(),
  segments: [],
  segVideo: null,
  invite: null,
  mediaToken: '',
  tokenExp: 0,
  samples: [],
  offset: 0,
  codecs: null,
  ui: null,
  player: null,
  reported: null,
  lastSeekAt: 0,
  seekLead: 0.5,
  seekStartedAt: 0,
  unread: 0,
  activeTab: 'queue',
  pingTimer: null,
  tokenTimer: null,
};

function randomId() {
  const chars = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789';
  const a = new Uint8Array(22);
  crypto.getRandomValues(a);
  return [...a].map((x) => chars[x % chars.length]).join('');
}

function clientId() {
  let id = localStorage.getItem('rt_client_id');
  if (!id || !/^[A-Za-z0-9_-]{1,64}$/.test(id)) {
    id = randomId();
    localStorage.setItem('rt_client_id', id);
  }
  return id;
}

function tabId() {
  let id = sessionStorage.getItem('rt_tab_id');
  if (!id) {
    id = randomId();
    sessionStorage.setItem('rt_tab_id', id);
  }
  return id;
}

function serverNow() {
  return Date.now() / 1000 + st.offset;
}

function send(msg) {
  if (st.ws && st.ws.readyState === WebSocket.OPEN) st.ws.send(JSON.stringify(msg));
}

// ---------- full-page states ----------

function fatal(title, text) {
  st.fatal = true;
  if (st.ws) st.ws.close();
  if (st.player) st.player.unload();
  clearInterval(st.pingTimer);
  clearTimeout(st.tokenTimer);
  clear(app).append(el('main', { class: 'narrow' },
    el('section', { class: 'card center' },
      el('h1', {}, title),
      text ? el('p', { class: 'muted' }, text) : null,
      el('a', { class: 'button', href: './' }, 'Zur Startseite'))));
}

function nameGate(error) {
  const input = el('input', { name: 'name', maxlength: 32, autocomplete: 'nickname', placeholder: 'Dein Name', required: true });
  input.value = localStorage.getItem('rt_name') || '';
  const dice = el('button', {
    type: 'button', class: 'dice', title: 'Zufälligen Namen erzeugen',
    onclick: async () => {
      try { input.value = (await api('api/random-name')).name; } catch (e) { toast(e.message, { kind: 'error' }); }
    },
  }, '🎲');
  const form = el('form', { class: 'gate' },
    el('h1', {}, st.roomName ? `„${st.roomName}“` : 'Raum beitreten'),
    el('label', { for: 'gate-name' }, 'Wie heißt du?'),
    el('div', { class: 'row' }, input, dice),
    error ? el('p', { class: 'error' }, error) : null,
    el('button', { class: 'primary', type: 'submit' }, 'Beitreten'),
    el('p', { class: 'muted small' }, 'Der Name wird nur in diesem Browser gespeichert.'));
  input.id = 'gate-name';
  form.addEventListener('submit', (ev) => {
    ev.preventDefault();
    localStorage.setItem('rt_name', input.value.trim());
    connect();
  });
  clear(app).append(el('main', { class: 'narrow' }, el('section', { class: 'card' }, form)));
  input.focus();
}

// ---------- connection ----------

function wsUrl() {
  const u = new URL(`ws/${encodeURIComponent(st.token)}`, document.baseURI);
  u.protocol = u.protocol === 'https:' ? 'wss:' : 'ws:';
  return u.toString();
}

function connect() {
  if (st.fatal) return;
  st.welcomed = false;
  const ws = new WebSocket(wsUrl());
  st.ws = ws;
  ws.onopen = () => {
    ws.send(JSON.stringify({
      t: 'hello',
      name: st.me && st.me.logged_in ? null : localStorage.getItem('rt_name'),
      client_id: clientId(),
      tab_id: tabId(),
    }));
  };
  ws.onmessage = (ev) => {
    let msg;
    try { msg = JSON.parse(ev.data); } catch { return; }
    handle(msg);
  };
  ws.onclose = () => {
    if (st.ws !== ws || st.fatal) return;
    clearInterval(st.pingTimer);
    if (st.ui) st.ui.conn.classList.remove('hidden');
    scheduleReconnect();
  };
}

async function scheduleReconnect() {
  const delay = RECONNECT_DELAYS[Math.min(st.attempt, RECONNECT_DELAYS.length - 1)];
  st.attempt++;
  await new Promise((r) => setTimeout(r, delay * 1000));
  try {
    await api(`api/join/${encodeURIComponent(st.token)}`);
  } catch (e) {
    if (e.status === 404) {
      fatal('Raum nicht gefunden', 'Diesen Raum gibt es nicht (mehr). Frag nach einem neuen Link.');
      return;
    }
  }
  connect();
}

function startPings() {
  clearInterval(st.pingTimer);
  let n = 0;
  const burst = setInterval(() => {
    send({ t: 'ping', c: Date.now() / 1000 });
    if (++n >= 5) clearInterval(burst);
  }, 200);
  st.pingTimer = setInterval(() => send({ t: 'ping', c: Date.now() / 1000 }), 10000);
}

function scheduleTokenRefresh() {
  clearTimeout(st.tokenTimer);
  const ms = Math.max(60, st.tokenExp - Date.now() / 1000 - 3600) * 1000;
  st.tokenTimer = setTimeout(() => send({ t: 'refresh_token' }), Math.min(ms, 2 ** 31 - 1));
}

// ---------- messages ----------

function handle(m) {
  switch (m.t) {
    case 'welcome': return onWelcome(m);
    case 'pong': {
      st.samples.push({ c0: m.c, s: m.s, c1: Date.now() / 1000 });
      if (st.samples.length > 15) st.samples.shift();
      st.offset = estimateOffset(st.samples);
      return;
    }
    case 'playback':
      st.playback = m.playback;
      st.current = m.current;
      renderNow();
      syncPlayer(true);
      return;
    case 'queue': st.queue = m.queue; renderQueue(); return;
    case 'history': st.history = m.history; renderHistory(); return;
    case 'members': st.members = m.members; renderMembers(); renderNow(); return;
    case 'chat': addChat(m.line); return;
    case 'segments':
      st.segments = m.segments;
      st.segVideo = m.video;
      if (st.player) st.player.setSegments(m.segments, st.playback && st.playback.duration);
      return;
    case 'media':
      st.media.set(m.video, m.status);
      renderQueue();
      renderNow();
      if (st.current && st.current.video === m.video) syncPlayer(true);
      return;
    case 'skipped': {
      const len = Math.round(m.to - m.from);
      toast(`${CATEGORY_NAMES[m.category] || m.category} übersprungen (${len} s)`, {
        actionLabel: 'Rückgängig',
        onAction: () => send({ t: 'undo_skip', uuid: m.uuid }),
        timeout: 8000,
      });
      return;
    }
    case 'token':
      st.mediaToken = m.media_token;
      st.tokenExp = m.token_exp;
      if (st.player) st.player.token = m.media_token;
      scheduleTokenRefresh();
      return;
    case 'invite': {
      st.invite = m.url;
      try {
        const u = new URL(m.url);
        st.token = u.pathname.split('/').filter(Boolean).pop();
        history.replaceState(null, '', u.pathname);
      } catch { /* keep old */ }
      renderSettings();
      return;
    }
    case 'room': st.room = m.room; renderTitle(); renderSettings(); return;
    case 'renamed':
      st.name = m.name;
      if (!(st.me && st.me.logged_in)) localStorage.setItem('rt_name', m.name);
      renderMembers();
      return;
    case 'kicked': return fatal('Du wurdest aus dem Raum entfernt.', null);
    case 'deleted': return fatal('Dieser Raum wurde gelöscht.', null);
    case 'error':
      if (!st.welcomed) {
        if (m.message === BAN_MESSAGE) return fatal(BAN_MESSAGE, null);
        st.fatal = false;
        st.ws.onclose = null;
        st.ws.close();
        return nameGate(m.message);
      }
      toast(m.message, { kind: 'error' });
      return;
    default:
  }
}

function onWelcome(m) {
  st.welcomed = true;
  st.attempt = 0;
  st.you = m.you;
  st.owner = m.owner;
  st.name = m.name;
  st.room = m.room;
  st.members = m.members;
  st.playback = m.playback;
  st.current = m.current;
  st.queue = m.queue;
  st.history = m.history;
  st.mediaToken = m.media_token;
  st.tokenExp = m.token_exp;
  st.media = new Map(m.media.map((e) => [e.video, e.status]));
  st.segments = m.segments;
  st.segVideo = m.current ? m.current.video : null;
  st.invite = m.invite || st.invite;
  st.offset = m.server_time - Date.now() / 1000;
  st.samples = [];
  st.reported = null;
  if (!st.ui) buildUi();
  st.ui.conn.classList.add('hidden');
  if (st.player) st.player.token = st.mediaToken;
  clear(st.ui.chatList);
  for (const line of m.chat) addChat(line, true);
  st.unread = 0;
  renderTitle();
  renderAll();
  startPings();
  scheduleTokenRefresh();
  if (st.player && st.player.loaded) st.player.loaded = null; // reload with the new token/state
  syncPlayer(true);
}

// ---------- UI ----------

function tabButton(id, label) {
  const b = el('button', { class: 'tab', role: 'tab', dataset: { tab: id }, onclick: () => showTab(id) }, label);
  return b;
}

function showTab(id) {
  st.activeTab = id;
  for (const b of st.ui.tabs.querySelectorAll('.tab')) b.classList.toggle('active', b.dataset.tab === id);
  for (const p of st.ui.panels.children) p.classList.toggle('hidden', p.dataset.panel !== id);
  if (id === 'chat') {
    st.unread = 0;
    renderTabLabels();
    st.ui.chatList.scrollTop = st.ui.chatList.scrollHeight;
    st.ui.chatInput.focus({ preventScroll: true });
  }
}

function buildUi() {
  const playerRoot = el('div', { class: 'player' });
  const ui = {};
  st.ui = ui;
  ui.title = el('h1', { class: 'room-title' });
  ui.online = el('span', { class: 'badge' });
  ui.settingsBtn = el('button', { class: 'ghost hidden', onclick: openSettings }, '⚙ Einstellungen');
  ui.conn = el('div', { class: 'conn hidden' }, 'Verbindung verloren – verbinde neu…');
  ui.nowTitle = el('div', { class: 'now-title' });
  ui.nowMeta = el('div', { class: 'now-meta muted' });
  ui.waiting = el('div', { class: 'waiting muted' });

  const addInput = el('input', { name: 'url', placeholder: 'YouTube-Link oder Playlist einfügen', autocomplete: 'off' });
  const addForm = el('form', { class: 'add' }, addInput, el('button', { class: 'primary', type: 'submit' }, 'Hinzufügen'));
  addForm.addEventListener('submit', (ev) => {
    ev.preventDefault();
    const url = addInput.value.trim();
    if (!url) return;
    send({ t: 'add', url });
    addInput.value = '';
    toast('Wird hinzugefügt…', { timeout: 2000 });
  });

  ui.queueList = el('ol', { class: 'queue' });
  ui.chatList = el('div', { class: 'chat-list', role: 'log' });
  ui.chatInput = el('input', { name: 'chat', maxlength: 500, placeholder: 'Nachricht…', autocomplete: 'off' });
  const chatForm = el('form', { class: 'chat-form' }, ui.chatInput, el('button', { type: 'submit' }, 'Senden'));
  chatForm.addEventListener('submit', (ev) => {
    ev.preventDefault();
    const text = ui.chatInput.value.trim();
    if (!text) return;
    send({ t: 'chat', text });
    ui.chatInput.value = '';
  });
  ui.memberList = el('ul', { class: 'members' });
  ui.renameInput = el('input', { name: 'rename', maxlength: 32, autocomplete: 'nickname' });
  const renameForm = el('form', { class: 'rename' },
    el('label', {}, 'Dein Name'), ui.renameInput, el('button', { type: 'submit' }, 'Ändern'));
  renameForm.addEventListener('submit', (ev) => {
    ev.preventDefault();
    send({ t: 'rename', name: ui.renameInput.value });
  });
  ui.historyList = el('ul', { class: 'history' });

  ui.tabs = el('nav', { class: 'tabs', role: 'tablist' },
    tabButton('queue', 'Warteschlange'), tabButton('chat', 'Chat'),
    tabButton('members', 'Mitglieder'), tabButton('history', 'Verlauf'));
  ui.panels = el('div', { class: 'panels' },
    el('div', { dataset: { panel: 'queue' } }, ui.queueList),
    el('div', { class: 'chat-panel', dataset: { panel: 'chat' } }, ui.chatList, chatForm),
    el('div', { dataset: { panel: 'members' } }, renameForm, ui.memberList),
    el('div', { dataset: { panel: 'history' } }, ui.historyList));

  ui.dialog = el('dialog', { class: 'settings' });
  ui.kickDialog = el('dialog', { class: 'kick' });

  clear(app).append(el('div', { class: 'room-layout' },
    el('header', { class: 'topbar' },
      el('a', { class: 'brand', href: './' }, el('span', { class: 'logo' }, '▶'), 'rusttogether'),
      ui.title, ui.online, el('span', { class: 'spacer' }), ui.settingsBtn),
    ui.conn,
    el('div', { class: 'main' },
      el('section', { class: 'stage' },
        playerRoot,
        el('div', { class: 'now' }, ui.nowTitle, ui.nowMeta, ui.waiting),
        addForm),
      el('aside', { class: 'side' }, ui.tabs, ui.panels))),
  ui.dialog, ui.kickDialog);
  showTab('queue');

  try {
    st.player = new Player(playerRoot);
    if (!st.player.supported) throw new Error('unsupported');
  } catch {
    st.player = null;
    clear(playerRoot).append(el('div', { class: 'player-overlay' },
      el('p', {}, 'Dein Browser kann diese Videos leider nicht abspielen. Chat und Warteschlange funktionieren trotzdem.')));
    return;
  }
  const p = st.player;
  p.on('play', () => send({ t: 'play' }));
  p.on('pause', () => send({ t: 'pause' }));
  p.on('next', () => send({ t: 'next' }));
  p.on('seek', (t) => send({ t: 'seek', pos: t }));
  p.on('resync', () => {
    st.samples = [];
    startPings();
    st.lastSeekAt = 0;
    setTimeout(() => syncPlayer(true, true), 1200);
  });
  p.on('ended', () => { if (st.current) send({ t: 'ended', video: st.current.video }); });
  p.on('canplay', () => reportState());
  p.on('buffering', () => reportState());
  p.video.addEventListener('playing', () => {
    if (st.seekStartedAt) {
      st.seekLead = Math.min(2, Math.max(0, (Date.now() - st.seekStartedAt) / 1000));
      st.seekStartedAt = 0;
    }
    reportState();
  });
  p.video.addEventListener('pause', () => reportState());
  p.on('error', (err) => {
    console.warn('Player-Fehler', err);
    if (err && err.severity === 2) {
      p.showOverlay(el('p', {}, `Wiedergabefehler (${err.code}).`),
        el('button', { onclick: () => { p.loaded = null; syncPlayer(true); } }, 'Erneut laden'));
    }
  });
  setInterval(() => syncPlayer(false), 500);
  document.addEventListener('keydown', onKey);
}

function renderAll() {
  renderNow();
  renderQueue();
  renderMembers();
  renderHistory();
  renderSettings();
  renderTabLabels();
}

function renderTitle() {
  const name = (st.room && st.room.name) || st.roomName;
  st.ui.title.textContent = name;
  document.title = `${name} – rusttogether`;
  st.ui.settingsBtn.classList.toggle('hidden', !st.owner);
}

function renderTabLabels() {
  const labels = {
    queue: `Warteschlange (${st.queue.length})`,
    chat: st.unread ? `Chat (${st.unread})` : 'Chat',
    members: `Mitglieder (${st.members.length})`,
    history: 'Verlauf',
  };
  for (const b of st.ui.tabs.querySelectorAll('.tab')) b.textContent = labels[b.dataset.tab];
}

function statusOf(video) {
  return st.media.get(video) || { state: 'unknown' };
}

function playable(status) {
  return status.state === 'streamable' || status.state === 'downloaded';
}

function formatSpeed(bps) {
  if (!bps) return null;
  const mb = bps / 1e6;
  return `${mb.toLocaleString('de-DE', { maximumFractionDigits: 1 })} MB/s`;
}

/** Status line + buttons for a video that is not directly playable. */
function mediaWidget(video, status) {
  switch (status.state) {
    case 'unknown':
    case 'resolving':
      return el('div', { class: 'media-status' }, el('span', { class: 'spinner' }), 'Wird vorbereitet…');
    case 'not_streamable':
    case 'failed':
      return el('div', { class: 'media-status error' },
        el('span', { text: status.reason }),
        el('button', { class: 'small', onclick: () => send({ t: 'download', video }) },
          status.state === 'failed' ? 'Erneut versuchen' : 'Herunterladen'));
    case 'downloading': {
      const pct = Math.max(0, Math.min(100, status.percent || 0));
      const bar = el('div', { class: 'progress-fill' });
      bar.style.width = `${pct}%`;
      const info = [`${pct.toFixed(0)} %`, formatSpeed(status.speed), status.eta != null ? `noch ${formatTime(status.eta)}` : null]
        .filter(Boolean).join(' · ');
      return el('div', { class: 'media-status' },
        el('div', { class: 'progress' }, bar),
        el('span', { class: 'small' }, `Wird heruntergeladen: ${info}`),
        el('button', { class: 'small', onclick: () => send({ t: 'cancel_download', video }) }, 'Abbrechen'));
    }
    default:
      return null;
  }
}

function renderNow() {
  if (!st.ui) return;
  const ui = st.ui;
  if (!st.current) {
    ui.nowTitle.textContent = 'Nichts läuft gerade';
    ui.nowMeta.textContent = 'Füge unten einen YouTube-Link ein, um loszulegen.';
  } else {
    ui.nowTitle.textContent = st.current.title;
    ui.nowMeta.textContent = `${formatTime(st.current.duration)} · hinzugefügt von ${st.current.added_by}`;
  }
  const loading = st.members.filter((m) => m.state === 'loading').length;
  ui.waiting.textContent = st.current && !st.playback.playing && loading > 0
    ? `${loading} ${loading === 1 ? 'lädt' : 'laden'} noch…` : '';
  ui.online.textContent = `${st.members.length} online`;
  if (st.player) {
    if (!st.current) {
      st.player.showOverlay(el('p', { class: 'muted' }, 'Füge ein Video hinzu, um loszulegen.'));
    } else {
      const status = statusOf(st.current.video);
      if (playable(status)) {
        if (st.player.overlay.dataset.kind !== 'play') st.player.showOverlay();
      } else {
        st.player.overlay.dataset.kind = 'status';
        st.player.showOverlay(mediaWidget(st.current.video, status));
      }
    }
  }
}

function thumb(video) {
  return el('img', {
    class: 'thumb', loading: 'lazy', alt: '',
    src: `thumb/${video}?t=${encodeURIComponent(st.mediaToken)}`,
  });
}

function renderQueue() {
  if (!st.ui) return;
  const list = clear(st.ui.queueList);
  if (!st.queue.length) list.append(el('li', { class: 'empty muted' }, 'Die Warteschlange ist leer.'));
  st.queue.forEach((e, i) => {
    const li = el('li', { class: 'entry', draggable: 'true', dataset: { id: e.id, index: i } },
      thumb(e.video),
      el('div', { class: 'entry-body' },
        el('div', { class: 'entry-title', title: e.title }, e.title),
        el('div', { class: 'muted small' }, `${formatTime(e.duration)} · ${e.added_by}`),
        mediaWidget(e.video, statusOf(e.video))),
      el('div', { class: 'entry-actions' },
        el('button', { class: 'icon', title: 'Jetzt abspielen', onclick: () => send({ t: 'play_now', entry: e.id }) }, '▶'),
        el('button', { class: 'icon', title: 'Nach oben', disabled: i === 0, onclick: () => send({ t: 'move', entry: e.id, to: i - 1 }) }, '↑'),
        el('button', { class: 'icon', title: 'Nach unten', disabled: i === st.queue.length - 1, onclick: () => send({ t: 'move', entry: e.id, to: i + 1 }) }, '↓'),
        el('button', { class: 'icon', title: 'Entfernen', onclick: () => send({ t: 'remove', entry: e.id }) }, '✕')));
    li.addEventListener('dragstart', (ev) => {
      ev.dataTransfer.setData('text/plain', String(e.id));
      ev.dataTransfer.effectAllowed = 'move';
      li.classList.add('dragging');
    });
    li.addEventListener('dragend', () => li.classList.remove('dragging'));
    li.addEventListener('dragover', (ev) => {
      ev.preventDefault();
      const r = li.getBoundingClientRect();
      const after = ev.clientY > r.top + r.height / 2;
      li.classList.toggle('drop-before', !after);
      li.classList.toggle('drop-after', after);
    });
    li.addEventListener('dragleave', () => li.classList.remove('drop-before', 'drop-after'));
    li.addEventListener('drop', (ev) => {
      ev.preventDefault();
      li.classList.remove('drop-before', 'drop-after');
      const id = Number(ev.dataTransfer.getData('text/plain'));
      const from = st.queue.findIndex((q) => q.id === id);
      if (from < 0) return;
      const r = li.getBoundingClientRect();
      let to = i + (ev.clientY > r.top + r.height / 2 ? 1 : 0);
      if (to > from) to -= 1;
      if (to !== from) send({ t: 'move', entry: id, to });
    });
    list.append(li);
  });
  renderTabLabels();
}

function addChat(line, silent) {
  const ui = st.ui;
  const time = new Date(line.ts * 1000).toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' });
  const row = line.from
    ? el('div', { class: 'msg' }, el('span', { class: 'ts' }, time), el('b', {}, line.from), el('span', {}, line.text))
    : el('div', { class: 'msg system' }, el('span', { class: 'ts' }, time), el('span', {}, line.text));
  const atBottom = ui.chatList.scrollHeight - ui.chatList.scrollTop - ui.chatList.clientHeight < 40;
  ui.chatList.append(row);
  while (ui.chatList.children.length > 100) ui.chatList.firstChild.remove();
  if (atBottom || silent) ui.chatList.scrollTop = ui.chatList.scrollHeight;
  if (!silent && st.activeTab !== 'chat' && line.from) {
    st.unread++;
    renderTabLabels();
  }
}

function renderMembers() {
  if (!st.ui) return;
  const list = clear(st.ui.memberList);
  if (document.activeElement !== st.ui.renameInput) st.ui.renameInput.value = st.name;
  for (const m of st.members) {
    const av = m.avatar
      ? el('img', { class: 'avatar', src: m.avatar, alt: '' })
      : el('span', { class: 'avatar initials' }, initials(m.name));
    list.append(el('li', { class: 'member' },
      av,
      el('span', { class: 'member-name' }, m.name, m.id === st.you ? ' (du)' : ''),
      m.owner ? el('span', { class: 'badge owner', title: 'Raumbesitzer' }, '👑') : null,
      el('span', { class: `state state-${m.state}` }, STATE_LABELS[m.state] || m.state),
      st.owner && m.id !== st.you
        ? el('button', { class: 'small danger', onclick: () => openKick(m) }, 'Rauswerfen') : null));
  }
  renderTabLabels();
}

function renderHistory() {
  if (!st.ui) return;
  const list = clear(st.ui.historyList);
  if (!st.history.length) list.append(el('li', { class: 'empty muted' }, 'Noch nichts gesehen.'));
  for (const h of st.history) {
    list.append(el('li', { class: 'entry' },
      thumb(h.video),
      el('div', { class: 'entry-body' },
        el('div', { class: 'entry-title', title: h.title }, h.title),
        el('div', { class: 'muted small' }, formatTime(h.duration))),
      el('button', { class: 'small', onclick: () => send({ t: 'requeue', video: h.video }) }, 'Nochmal einreihen')));
  }
}

function openKick(m) {
  const d = st.ui.kickDialog;
  clear(d).append(
    el('h2', {}, `${m.name} rauswerfen?`),
    el('p', { class: 'muted' }, 'Mit „Link erneuern“ wird der Einladungslink ausgetauscht. Alle, die gerade im Raum sind, bekommen den neuen Link automatisch.'),
    el('div', { class: 'row' },
      el('button', { class: 'danger', onclick: () => { send({ t: 'kick', member: m.id, relink: false }); d.close(); } }, 'Rauswerfen'),
      el('button', { class: 'danger', onclick: () => { send({ t: 'kick', member: m.id, relink: true }); d.close(); } }, 'Rauswerfen und Link erneuern'),
      el('button', { class: 'ghost', onclick: () => d.close() }, 'Abbrechen')));
  d.showModal();
}

function renderSettings() {
  if (!st.ui || !st.owner || !st.room) return;
  const d = st.ui.dialog;
  const cats = new Set(st.room.categories);
  const boxes = ALL_CATEGORIES.map((c) => {
    const cb = el('input', { type: 'checkbox', value: c, checked: cats.has(c) });
    cb.addEventListener('change', () => {
      const chosen = [...d.querySelectorAll('input[type=checkbox]:checked')].map((x) => x.value);
      send({ t: 'set_categories', categories: chosen });
    });
    return el('label', { class: 'check' }, cb, el('span', { class: 'swatch', dataset: { cat: c } }), CATEGORY_NAMES[c]);
  });
  const link = el('input', { class: 'link-field', readonly: true, value: st.invite || '' });
  const wasOpen = d.open;
  clear(d).append(
    el('h2', {}, 'Raumeinstellungen'),
    el('h3', {}, 'Einladungslink'),
    el('div', { class: 'row' }, link,
      el('button', { onclick: async () => toast(await copyText(link.value) ? 'Link kopiert' : 'Kopieren fehlgeschlagen') }, 'Kopieren')),
    el('button', {
      onclick: async () => {
        if (!confirm('Neuen Link erzeugen? Der alte Link funktioniert dann nicht mehr. Wer gerade im Raum ist, bleibt drin.')) return;
        try {
          await api(`api/rooms/${st.room.id}/invite`, { method: 'POST' });
        } catch (e) { toast(e.message, { kind: 'error' }); }
      },
    }, 'Link erneuern'),
    el('h3', {}, 'SponsorBlock: automatisch überspringen'),
    el('div', { class: 'checks' }, boxes),
    el('div', { class: 'row end' }, el('button', { class: 'primary', onclick: () => d.close() }, 'Fertig')));
  if (wasOpen && !d.open) d.showModal();
}

function openSettings() {
  renderSettings();
  st.ui.dialog.showModal();
}

// ---------- playback sync ----------

function reportState() {
  const p = st.player;
  if (!p || !st.current || p.loaded !== st.current.video) return;
  let state;
  if (p.shaka.isBuffering()) state = 'buffering';
  else if (!p.video.paused) state = 'playing';
  else if (p.video.readyState >= 3) state = 'ready';
  else state = 'loading';
  const key = `${state}|${st.current.video}`;
  if (key === st.reported) return;
  st.reported = key;
  send({ t: 'status', state, video: st.current.video });
}

function tryPlay() {
  const p = st.player;
  p.video.play().then(() => {
    if (p.overlay.dataset.kind === 'play') { p.overlay.dataset.kind = ''; p.showOverlay(); }
  }).catch((err) => {
    if (err && err.name === 'NotAllowedError' && p.overlay.dataset.kind !== 'play') {
      p.overlay.dataset.kind = 'play';
      p.showOverlay(el('button', {
        class: 'primary big',
        onclick: () => { p.overlay.dataset.kind = ''; p.showOverlay(); syncPlayer(true); },
      }, '▶ Zum Mitschauen klicken'));
    }
  });
}

let loading = false;

async function ensureLoaded() {
  const p = st.player;
  const cur = st.current;
  if (!cur) {
    if (p.loaded || p.loadSeq) await p.unload();
    return false;
  }
  if (p.loaded === cur.video) return true;
  if (!playable(statusOf(cur.video)) || loading) return false;
  loading = true;
  try {
    if (!st.codecs) st.codecs = await pickCodecs();
    const start = expectedPosition(st.playback, serverNow());
    st.reported = null;
    const ok = await p.load(cur.video, st.mediaToken, st.codecs, start, cur.duration);
    if (ok && st.segVideo === cur.video) p.setSegments(st.segments, cur.duration);
    reportState();
    return ok && st.current && st.current.video === cur.video;
  } catch (err) {
    console.warn('Laden fehlgeschlagen', err);
    p.showOverlay(el('p', {}, 'Das Video konnte nicht geladen werden.'),
      el('button', { onclick: () => syncPlayer(true) }, 'Erneut versuchen'));
    return false;
  } finally {
    loading = false;
  }
}

async function syncPlayer(immediate, forceSeek) {
  const p = st.player;
  if (!p || !st.playback) return;
  if (!(await ensureLoaded())) return;
  const pb = st.playback;
  const v = p.video;
  const exp = expectedPosition(pb, serverNow());
  const now = Date.now();
  if (pb.playing && v.paused && !v.ended && p.overlay.dataset.kind !== 'play') tryPlay();
  if (!pb.playing && !v.paused) v.pause();
  const d = forceSeek ? { kind: 'seek', lead: pb.playing ? st.seekLead : 0 } : decideSync({
    playing: pb.playing,
    buffering: p.shaka.isBuffering(),
    seeking: v.seeking,
    drift: v.currentTime - exp,
    rate: p.rate,
    msSinceSeek: immediate ? Infinity : now - st.lastSeekAt,
    // room commands (seek, skip) land on the exact position; only catch-up seeks aim ahead
    lead: immediate ? 0 : st.seekLead,
  });
  if (d.kind === 'seek') {
    st.lastSeekAt = now;
    st.seekStartedAt = pb.playing ? now : 0;
    p.setRate(1);
    v.currentTime = Math.min(exp + d.lead, pb.duration || Infinity);
  } else if (d.kind === 'rate') {
    p.setRate(d.rate);
  }
  reportState();
}

function onKey(ev) {
  const t = ev.target;
  if (ev.ctrlKey || ev.metaKey || ev.altKey) return;
  if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable)) return;
  if (st.ui.dialog.open || st.ui.kickDialog.open) return;
  const p = st.player;
  if (!p || !st.playback) return;
  const pos = expectedPosition(st.playback, serverNow());
  switch (ev.key) {
    case ' ':
      ev.preventDefault();
      send({ t: st.playback.playing ? 'pause' : 'play' });
      break;
    case 'ArrowLeft':
      ev.preventDefault();
      send({ t: 'seek', pos: Math.max(0, pos - 5) });
      break;
    case 'ArrowRight':
      ev.preventDefault();
      send({ t: 'seek', pos: pos + 5 });
      break;
    case 'f':
      p.toggleFullscreen();
      break;
    case 'm':
      p.toggleMute();
      break;
    default:
  }
}

// ---------- start ----------

async function main() {
  try {
    const info = await api(`api/join/${encodeURIComponent(st.token)}`);
    st.roomName = info.room_name;
  } catch (e) {
    if (e.status === 404) {
      fatal('Raum nicht gefunden', 'Diesen Raum gibt es nicht (mehr). Frag nach einem neuen Link.');
    } else {
      fatal('Server nicht erreichbar', e.message);
      st.fatal = false;
    }
    return;
  }
  try {
    st.me = await api('api/me');
  } catch {
    st.me = { logged_in: false };
  }
  if (st.me.logged_in || localStorage.getItem('rt_name')) connect();
  else nameGate();
}

main();

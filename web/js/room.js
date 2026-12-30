import { api, appName, el, clear, copyText, toast, brand, confirmDialog, closeDialog, animateEscape, avatar } from './api.js';
import { estimateOffset, expectedPosition, formatTime, SyncController } from './sync.js';
import { Player, pickCodecs, CATEGORY_NAMES } from './player.js';
import { icon } from './icons.js';
import { openAdmin } from './admin.js';
import { requestSignal } from './connection.js';
import { tokenize, stackZeroWidth, completeEmote, nameColor, splitTimes } from './chat.js';
import { buildGifPicker } from './gifs.js';
import { footer } from './footer.js';
import { isLink, formatViews, waitingText, guestAvatar, SearchQueue, Seen, keepInputs, retryDelay } from './ui.js';
import { jellyfinBrowser, baseVideo, isJellyfin } from './jellyfin.js';
import { updatePage } from './update.js';
import { eventOn, setClockOffset } from './events.js';
import { allEggsFound } from './party.js';
import { bindGestures, shortsBar } from './shorts.js';

/** Same limit as the server. */
const MAX_NAME = 20;
const savedName = () => [...(localStorage.getItem('rt_name') || '')].slice(0, MAX_NAME).join('').trim();

const BAN_MESSAGE = 'Du wurdest aus diesem Raum gebannt.';
const RECONNECT_DELAYS = [1, 2, 4];
const ALL_CATEGORIES = Object.keys(CATEGORY_NAMES);
const STATE_LABELS = { loading: 'lädt', ready: 'bereit', playing: 'schaut', buffering: 'puffert' };
const STATE_ICONS = { loading: 'spinner', ready: 'check', playing: 'play', buffering: 'spinner' };
const RECENT_REACTIONS = 'rt_recent_reactions';
const CHAT_KEEP = 150;
const LOG_KEEP = 200;

// Each visit owns its socket, timers and UI, including callbacks still awaiting a reply.
export function mount(app, { signal, refresh, changeScene, connection, onLeave }) {
  /** Keys already shown, so re-renders animate only what is new. */
  const seen = { members: new Seen(), queue: new Seen(), history: new Seen() };
  const visit = new AbortController();
  /** Listeners of the room view; it can be built again after a password or name question. */
  let view = new AbortController();
  let syncTimer;
  let pingBurst;
  let resyncTimer;
  let reconnectTimer;
  let socketTimeout;
  let lastPongAt = 0;
  signal.addEventListener('abort', () => {
    teardown();
    // the address changes right after this; a reload of the same room keeps the login
    queueMicrotask(() => {
      if (!location.pathname.endsWith(`/r/${st.token}`)) endRoomLogin();
    });
  }, { once: true });

  const st = {
    token: location.pathname.split('/').filter(Boolean).pop(),
    me: null,
    roomName: '',
    ws: null,
    welcomed: false,
    fatal: false,
    attempt: 0,
    you: null,
    owner: false,
    /** Owner or admin: may kick, ban and unban. */
    moderator: false,
    bans: [],
    joinCode: '',
    passwordNeeded: false,
    klipyKey: null,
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
    // Safari (and every browser on iOS) stutters audibly on each playbackRate change: sync by seeking only
    sync: new SyncController({ rateOk: !/Apple/.test(navigator.vendor || '') }),
    unread: 0,
    activeTab: 'queue',
    pingTimer: null,
    tokenTimer: null,
    chatLines: [],
    emotes: new Map(),
    emoteNames: [],
    completion: null,
    shorts: null,
    /** Shorts seen in this visit, to tell scrolling back from going on. */
    shortsSeen: [],
  };
  onLeave((duration) => st.player?.fadeOut(duration));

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

  function passwordKey() {
    return `rt_pw_${st.token}`;
  }

  function serverNow() {
    return Date.now() / 1000 + st.offset;
  }

  function send(msg) {
    if (st.ws && st.ws.readyState === WebSocket.OPEN) st.ws.send(JSON.stringify(msg));
  }

  function watchUrl(video) {
    return `https://www.youtube.com/watch?v=${video}`;
  }

  // ---------- full-page states ----------

  function pageShell(...children) {
    return el('div', { class: 'gate-wrap' },
      el('header', { class: 'topbar' }, brand()),
      el('div', { class: 'intro' }), ...children, footer());
  }

  /** Ends the visit: no reconnects, no video, no timers. */
  function teardown() {
    st.fatal = true;
    visit.abort();
    view.abort();
    connection.socket(null);
    clearTimeout(reconnectTimer);
    clearTimeout(socketTimeout);
    clearInterval(syncTimer);
    clearInterval(pingBurst);
    clearTimeout(resyncTimer);
    const ws = st.ws;
    st.ws = null;
    if (ws) {
      ws.onopen = ws.onmessage = ws.onclose = null;
      ws.close(1000);
    }
    st.player?.destroy();
    st.player = null;
    clearInterval(st.pingTimer);
    clearTimeout(st.tokenTimer);
  }

  /** A password or name question replaces the room: the next welcome builds it again. */
  function dropUi() {
    if (!st.ui) return;
    view.abort();
    clearInterval(syncTimer);
    clearTimeout(resyncTimer);
    st.player?.destroy();
    st.player = null;
    st.ui = null;
  }

  function fatal(title, text) {
    teardown();
    clear(app).append(pageShell(
      el('section', { class: 'note rose tilt-l center' },
        el('h2', {}, title),
        text ? el('p', {}, text) : null,
        el('a', { class: 'button primary', href: './' }, 'Zur Startseite'))));
  }

  /** A login that was only for this room ends with the visit. */
  async function endRoomLogin() {
    if (!st.me?.room_only) return;
    st.me = { logged_in: false };
    // if this fails, the server ends it a few minutes later
    try { await api('auth/logout', { method: 'POST' }); } catch { /* see above */ }
  }

  function leaveRoom() {
    const name = (st.room && st.room.name) || st.roomName;
    const loggedOut = !!st.me?.room_only;
    teardown();
    const ended = endRoomLogin();
    const watchMaster = st.me && st.me.can_create;
    clear(app).append(pageShell(
      el('section', { class: 'note mint tilt-l center' },
        el('span', { class: 'doodle' }, icon('door')),
        el('h2', {}, 'Du hast den Raum verlassen'),
        el('p', {}, name ? `„${name}“ läuft ohne dich weiter. ` : '', 'Mit dem Einladungslink kommst du jederzeit zurück.'),
        loggedOut ? el('p', { class: 'small muted' }, 'Deine Discord-Anmeldung galt nur für diesen Raum. Du bist jetzt abgemeldet.') : null,
        el('div', { class: 'row center-row' },
          el('button', { class: 'primary', onclick: () => ended.then(refresh) }, icon('door'), 'Wieder beitreten'),
          watchMaster ? el('a', { class: 'button', href: './' }, 'Zu meinen Räumen') : null))));
  }

  /** Discord login that comes back to this room. */
  function discordLoginUrl() {
    return `auth/login?next=${encodeURIComponent(`r/${st.token}`)}`;
  }

  async function discordLogout() {
    try { await api('auth/logout', { method: 'POST' }); } catch (e) { toast(e.message, { kind: 'error' }); return; }
    refresh();
  }

  function nameGate(error) {
    connection.socket(null);
    dropUi();
    const input = el('input', { name: 'name', maxlength: MAX_NAME, autocomplete: 'nickname', placeholder: 'Dein Name', required: true });
    input.value = savedName();
    const preview = el('img', { class: 'avatar big', alt: '' });
    const dice = el('button', {
      type: 'button', class: 'round accent', title: 'Zufälligen Namen erzeugen', 'aria-label': 'Zufälligen Namen erzeugen',
      onclick: async () => {
        try {
          input.value = (await api('api/random-name')).name;
          input.dispatchEvent(new Event('input'));
          dice.classList.remove('rolled');
          void dice.offsetWidth;
          dice.classList.add('rolled');
        } catch (e) { toast(e.message, { kind: 'error' }); }
      },
    }, icon('dice'));
    const pw = st.passwordNeeded && !sessionStorage.getItem(passwordKey()) ? passwordField('gate-pw') : null;
    const form = el('form', { class: 'gate' },
      el('p', { class: 'muted' }, 'Du wurdest eingeladen in'),
      el('h1', {}, st.roomName ? `„${st.roomName}“` : 'Raum beitreten'),
      el('label', { for: 'gate-name' }, 'Wie sollen dich die anderen nennen?'),
      el('div', { class: 'gate-name' }, preview, input, dice),
      pw ? el('label', { for: 'gate-pw' }, icon('lock'), ' Passwort des Raums') : null,
      pw,
      error ? el('p', { class: 'error' }, error) : null,
      el('button', { class: 'primary big wide', type: 'submit' }, icon('door'), 'Beitreten'),
      el('p', { class: 'muted small' }, 'Kein Konto nötig. Dieser Browser merkt sich deinen Namen.'),
      el('div', { class: 'gate-alt' },
        el('span', { class: 'or' }, 'Optional'),
        el('a', { class: 'button small discord', href: discordLoginUrl() }, icon('discord'), 'Mit Discord anmelden'),
        el('p', { class: 'muted tiny' }, 'Im Raum sehen die anderen deinen Discord-Namen und dein Profilbild.')));
    input.id = 'gate-name';
    const updatePreview = () => { preview.src = guestAvatar(input.value.trim() || '?'); };
    input.addEventListener('input', updatePreview);
    updatePreview();
    form.addEventListener('submit', (ev) => {
      ev.preventDefault();
      if (form.inert) return;
      form.inert = true;
      localStorage.setItem('rt_name', input.value.trim());
      if (pw) sessionStorage.setItem(passwordKey(), pw.value);
      changeScene(() => {
        clear(app).append(el('p', { class: 'muted center', role: 'status' }, 'Verbinde mit dem Raum…'));
        return connect();
      });
    });
    clear(app).append(pageShell(
      el('section', { class: 'note mint tilt-l' },
        el('span', { class: 'doodle' }, icon('popcorn')),
        form)));
    input.focus();
  }

  function passwordField(id) {
    return el('input', { id, type: 'password', name: 'password', maxlength: 100, autocomplete: 'current-password', required: true });
  }

  function passwordGate(error) {
    connection.socket(null);
    dropUi();
    const input = passwordField('gate-password');
    const form = el('form', { class: 'gate' },
      el('span', { class: 'doodle' }, icon('lock')),
      el('h1', {}, st.roomName ? `„${st.roomName}“` : 'Raum beitreten'),
      el('label', { for: 'gate-password' }, 'Dieser Raum hat ein Passwort'),
      input,
      error ? el('p', { class: 'error' }, error) : null,
      el('button', { class: 'primary big wide', type: 'submit' }, icon('door'), 'Beitreten'));
    form.addEventListener('submit', (ev) => {
      ev.preventDefault();
      if (form.inert) return;
      form.inert = true;
      sessionStorage.setItem(passwordKey(), input.value);
      changeScene(() => {
        clear(app).append(el('p', { class: 'muted center', role: 'status' }, 'Verbinde mit dem Raum…'));
        return connect();
      });
    });
    clear(app).append(pageShell(el('section', { class: 'note mint tilt-l' }, form)));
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
    let ready;
    const firstFrame = new Promise((resolve) => { ready = resolve; });
    const ws = new WebSocket(wsUrl());
    st.ws = ws;
    socketTimeout = setTimeout(() => ws.close(), 12000);
    ws.onopen = () => {
      ws.send(JSON.stringify({
        t: 'hello',
        // the login may have ended meanwhile: then the visitor stays as a guest with this name
        name: st.me?.logged_in ? [...st.me.name].slice(0, MAX_NAME).join('') : savedName(),
        client_id: clientId(),
        tab_id: tabId(),
        password: sessionStorage.getItem(passwordKey()),
      }));
    };
    ws.onmessage = (ev) => {
      let msg;
      try { msg = JSON.parse(ev.data); } catch { return; }
      handle(msg);
      if (st.fatal || (!st.welcomed && (msg.t === 'error' || msg.t === 'password_required'))) {
        clearTimeout(socketTimeout);
        ready();
      }
      // The server normally answers every 10 s. A proxy may keep a dead socket open.
      if (msg.t === 'welcome' || msg.t === 'pong') {
        lastPongAt = Date.now();
        watchSocket(ws, 25000);
        if (msg.t === 'welcome') ready();
      }
    };
    ws.onclose = () => {
      if (st.ws !== ws || st.fatal) return;
      st.sync.invalidate();
      st.welcomed = false;
      clearTimeout(socketTimeout);
      clearInterval(st.pingTimer);
      clearInterval(pingBurst);
      clearTimeout(st.tokenTimer);
      st.player?.video.pause();
      connection.socket(false);
      ready();
      scheduleReconnect();
    };
    return firstFrame;
  }

  /**
   * Closes a socket that stopped answering. A phone that unfreezes a background tab runs overdue timers
   * before the messages that queued up meanwhile, so an overdue check first asks once more and waits.
   */
  function watchSocket(ws, ms) {
    clearTimeout(socketTimeout);
    socketTimeout = setTimeout(() => {
      if (st.ws !== ws) return;
      const quiet = Date.now() - lastPongAt;
      if (quiet < 25000) return watchSocket(ws, 25000 - quiet);
      send({ t: 'ping', c: Date.now() / 1000 });
      socketTimeout = setTimeout(() => { if (st.ws === ws && Date.now() - lastPongAt >= 25000) ws.close(); }, 6000);
    }, ms);
  }

  function scheduleReconnect() {
    const delay = RECONNECT_DELAYS[Math.min(st.attempt, RECONNECT_DELAYS.length - 1)];
    st.attempt++;
    reconnectTimer = setTimeout(reconnect, delay * 1000);
  }

  async function reconnect() {
    try {
      await api(`api/join/${encodeURIComponent(st.token)}`, {
        signal: requestSignal(visit.signal, 4000),
      });
    } catch (e) {
      if (st.fatal) return;
      if (e.status === 404) {
        fatal('Raum nicht gefunden', 'Diesen Raum gibt es nicht (mehr). Frag nach einem neuen Link.');
      } else scheduleReconnect();
      return;
    }
    connect();
  }

  function startPings() {
    clearInterval(st.pingTimer);
    let n = 0;
    clearInterval(pingBurst);
    pingBurst = setInterval(() => {
      send({ t: 'ping', c: Date.now() / 1000 });
      if (++n >= 5) clearInterval(pingBurst);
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
        setClockOffset(st.offset);
        return;
      }
      case 'playback':
        if (m.current && m.current.id !== st.current?.id) {
          st.ui.search.started(m.current.video);
          if (st.shorts?.topic) slideShort(m.current.video);
        }
        st.playback = m.playback;
        st.current = m.current;
        // the room may wait for everyone after a seek: say again when this player is ready
        st.reported = null;
        renderNow();
        syncPlayer(true);
        return;
      case 'queue': st.queue = m.queue; st.ui.search.sync(); renderQueue(); return;
      case 'history': st.history = m.history; renderHistory(); return;
      case 'members': st.members = m.members; renderMembers(); renderNow(); return;
      case 'jellyfin': return onJellyfin(m);
      case 'shorts': st.shorts = m.shorts; renderShorts(); return;
      case 'chat': addChat(m.line); return;
      case 'log': addLog(m.line); return;
      case 'reaction': {
        const e = st.emotes.get(m.emote);
        if (e && st.player) st.player.react(`emote/${e.id}`, m.from);
        return;
      }
      case 'segments':
        st.segments = m.segments;
        st.segVideo = m.video;
        if (st.player) st.player.setSegments(m.segments, st.playback && st.playback.duration);
        return;
      case 'media':
        st.media.set(m.video, m.status);
        if (st.loadFailed?.video === m.video) st.loadFailed = null;
        updateQueueStatus(m.video);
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
          const pw = sessionStorage.getItem(passwordKey());
          sessionStorage.removeItem(passwordKey());
          st.token = u.pathname.split('/').filter(Boolean).pop();
          if (pw) sessionStorage.setItem(passwordKey(), pw);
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
      case 'kicked':
        return fatal(m.banned ? BAN_MESSAGE : 'Du wurdest aus dem Raum entfernt.', m.reason ? `Grund: ${m.reason}` : null);
      case 'password_required': {
        st.ws.onclose = null;
        st.ws.close();
        sessionStorage.removeItem(passwordKey());
        return passwordGate(m.wrong ? 'Das Passwort stimmt nicht.' : null);
      }
      case 'bans': st.bans = m.bans; renderSettings(); return;
      case 'join_code': st.joinCode = m.code; renderSettings(); return;
      case 'deleted': return fatal('Dieser Raum wurde gelöscht.', null);
      case 'error':
        if (!st.welcomed) {
          if (m.message.startsWith(BAN_MESSAGE)) {
            const reason = m.message.slice(BAN_MESSAGE.length).trim();
            return fatal(BAN_MESSAGE, reason || null);
          }
          if (m.message.startsWith('Zu viele falsche Passwörter')) {
            st.ws.onclose = null;
            st.ws.close();
            return passwordGate(m.message);
          }
          st.fatal = false;
          st.ws.onclose = null;
          st.ws.close();
          return nameGate(m.message);
        }
        st.ui.search.resetPending();
        toast(m.message, { kind: 'error' });
        return;
      default:
    }
  }

  function onWelcome(m) {
    // the server came back with a new version: this page is outdated
    if (updatePage(m.build)) return;
    st.sync.invalidate();
    st.welcomed = true;
    st.attempt = 0;
    st.you = m.you;
    st.owner = m.owner;
    st.moderator = m.owner || Array.isArray(m.bans);
    st.bans = m.bans || [];
    st.joinCode = m.join_code || '';
    st.name = m.name;
    st.room = m.room;
    st.members = m.members;
    st.playback = m.playback;
    st.current = m.current;
    st.shorts = m.shorts;
    st.queue = m.queue;
    st.history = m.history;
    st.mediaToken = m.media_token;
    st.tokenExp = m.token_exp;
    st.media = new Map(m.media.map((e) => [e.video, e.status]));
    st.segments = m.segments;
    st.segVideo = m.current ? m.current.video : null;
    st.invite = m.invite || st.invite;
    st.offset = m.server_time - Date.now() / 1000;
    setClockOffset(st.offset);
    st.samples = [];
    st.reported = null;
    st.loadFailed = null;
    // the login ended while the connection was gone
    if (st.me?.logged_in && !m.members.find((x) => x.id === m.you)?.discord) {
      st.me = { logged_in: false };
      st.ui?.discordHint.replaceWith(st.ui.discordHint = discordHint());
    }
    if (!st.ui) buildUi();
    st.ui.search.resetPending();
    if (st.player) st.player.token = st.mediaToken;
    st.chatLines = m.chat.slice(-CHAT_KEEP);
    renderChat();
    clear(st.ui.logList);
    for (const line of (m.log || []).slice(-LOG_KEEP)) addLog(line);
    st.unread = 0;
    renderTitle();
    renderAll();
    connection.socket(true);
    if (allEggsFound()) send({ t: 'egg' });
    startPings();
    scheduleTokenRefresh();
    if (st.player && st.player.loaded) st.player.loaded = null; // reload with the new token/state
    syncPlayer(true);
  }

  // ---------- UI ----------

  const TABS = [
    ['queue', 'queue', 'Liste'],
    ['chat', 'chat', 'Chat'],
    ['log', 'log', 'Log'],
    ['members', 'users', 'Gäste'],
    ['history', 'history', 'Verlauf'],
  ];

  function tabButton([id, ic, label]) {
    return el('button', { class: 'tab', role: 'tab', dataset: { tab: id }, onclick: () => showTab(id) },
      icon(ic), el('span', {}, label), el('span', { class: 'count hidden' }));
  }

  function showTab(id) {
    st.activeTab = id;
    for (const b of st.ui.tabs.querySelectorAll('.tab')) {
      const on = b.dataset.tab === id;
      b.classList.toggle('active', on);
      b.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    for (const p of st.ui.panels.children) p.classList.toggle('hidden', p.dataset.panel !== id);
    if (id === 'chat') {
      st.unread = 0;
      renderTabLabels();
      st.ui.chatList.scrollTop = st.ui.chatList.scrollHeight;
      st.ui.chatInput.focus({ preventScroll: true });
    }
    if (id === 'log') st.ui.logList.parentElement.scrollTop = st.ui.logList.parentElement.scrollHeight;
  }

  function thumb(video) {
    const img = el('img', {
      class: 'thumb', loading: 'lazy', alt: '',
      src: `thumb/${video}?t=${encodeURIComponent(st.mediaToken)}`,
    });
    // Jellyfin videos may have no picture: keep an empty frame
    img.addEventListener('error', () => img.replaceWith(el('div', { class: 'thumb' })), { once: true });
    return img;
  }

  // ---------- search (top bar) ----------

  function buildSearch() {
    const input = el('input', {
      name: 'q', placeholder: 'Video suchen oder Link einfügen', autocomplete: 'off', enterkeyhint: 'search',
      'aria-label': 'YouTube durchsuchen oder Link einfügen',
    });
    const clearBtn = el('button', { type: 'button', class: 'ghost round small clear-btn hidden', title: 'Leeren', 'aria-label': 'Leeren' }, icon('close'));
    const body = el('div');
    // admins search YouTube or the server's Jellyfin, once it is set up
    let jellyfinOn = false;
    let source = localStorage.getItem('rt_source') === 'jellyfin' ? 'jellyfin' : 'youtube';
    const sourceBtn = (id, label, iconName) => el('button', {
      type: 'button', role: 'radio', dataset: { source: id }, title: label, 'aria-label': label, onclick: () => setSource(id, true),
    }, icon(iconName), el('span', { class: 'label' }, label));
    const toggle = el('div', { class: 'source-toggle hidden', role: 'radiogroup', 'aria-label': 'Quelle' },
      el('span', { class: 'thumb-slide', 'aria-hidden': 'true' }),
      sourceBtn('youtube', 'YouTube', 'play'), sourceBtn('jellyfin', 'Jellyfin', 'film'));
    const panel = el('div', { class: 'results sheet hidden', role: 'region', 'aria-label': 'Suche' }, toggle, body);
    const jellyfinMode = () => jellyfinOn && source === 'jellyfin';
    const form = el('form', { role: 'search' }, icon('search'), input, clearBtn);
    const wrap = el('div', { class: 'search' }, form, panel);
    let seq = 0;
    const results = new SearchQueue();
    // The current video has already left the queue and can be added again.
    // Jellyfin entries count without their audio track.
    function sync() {
      results.update([...st.queue, ...st.queue.map((e) => ({ video: baseVideo(e.video) }))]);
      for (const button of panel.querySelectorAll('button[data-video]')) {
        const video = button.dataset.video;
        const disabled = results.has(video);
        if (button.disabled === disabled) continue;
        button.disabled = disabled;
        clear(button).append(icon(disabled ? 'check' : 'plus'), disabled ? 'Eingereiht' : 'Einreihen');
      }
    }

    const close = () => panel.classList.add('hidden');
    const syncClear = () => clearBtn.classList.toggle('hidden', !input.value);
    input.addEventListener('input', syncClear);
    clearBtn.addEventListener('click', () => { input.value = ''; syncClear(); reset(); input.focus(); open(); });
    input.addEventListener('keydown', (ev) => { if (ev.key === 'Escape') { close(); input.blur(); } });
    /** Forgets the results, also those still on their way. */
    const reset = () => { seq++; clear(body); close(); };
    /** A click into the search shows the last results, or where to search. */
    function open() {
      if (!panel.classList.contains('hidden')) return;
      if (body.childElementCount && input.value) panel.classList.remove('hidden');
      else if (jellyfinMode()) jellyfin.browse();
      else if (jellyfinOn) show(el('p', { class: 'muted small center' }, 'Suchbegriff oder Link eingeben.'));
    }
    input.addEventListener('focus', open);
    input.addEventListener('click', open);
    document.addEventListener('pointerdown', (ev) => { if (!wrap.contains(ev.target)) close(); }, { signal: view.signal });

    const show = (...children) => { clear(body).append(...children); panel.classList.remove('hidden'); };
    const head = (text, ...before) => el('div', { class: 'results-head' }, ...before, el('span', {}, text), el('span', { class: 'spacer' }),
      el('button', { type: 'button', class: 'ghost round small', title: 'Schließen', 'aria-label': 'Schließen', onclick: close }, icon('close')));

    const hitRow = (h) => {
      const add = el('button', { type: 'button', class: 'small accent', dataset: { video: h.video } }, icon('plus'), 'Einreihen');
      add.addEventListener('click', () => {
        results.pending.add(h.video);
        sync();
        send({ t: 'add', url: watchUrl(h.video) });
      });
      const meta = [h.channel, h.duration ? formatTime(h.duration) : null, formatViews(h.views)].filter(Boolean).join(' · ');
      return el('li', { class: 'hit' },
        thumb(h.video),
        el('div', {}, el('div', { class: 'hit-title', title: h.title }, h.title), el('div', { class: 'muted small' }, meta)),
        el('div', { class: 'row' }, add));
    };

    const jellyfin = jellyfinBrowser({
      show, head,
      add(video) {
        results.pending.add(baseVideo(video));
        sync();
        send({ t: 'add', url: video });
      },
      queued: (video) => results.has(video),
    });

    function setSource(id, chosen) {
      source = id;
      localStorage.setItem('rt_source', id);
      toggle.dataset.active = id;
      for (const b of toggle.querySelectorAll('button')) {
        b.classList.toggle('active', b.dataset.source === id);
        b.setAttribute('aria-checked', String(b.dataset.source === id));
      }
      const jf = jellyfinMode();
      input.placeholder = jf ? 'Jellyfin durchsuchen' : 'Video suchen oder Link einfügen';
      input.setAttribute('aria-label', jf ? 'Jellyfin durchsuchen' : 'YouTube durchsuchen oder Link einfügen');
      reset();
      if (!chosen) return;
      // the words already typed are searched in the new place
      const q = input.value.trim();
      if (q && !isLink(q)) form.requestSubmit();
      else open();
    }
    setSource(source, false);

    // Jellyfin searches while typing
    let typing = null;
    input.addEventListener('input', () => {
      clearTimeout(typing);
      if (!jellyfinMode()) return;
      const q = input.value.trim();
      if (isLink(q)) return;
      typing = setTimeout(() => {
        if (q.length >= 2) jellyfin.search(q);
        else if (!q) jellyfin.leaveSearch();
      }, 300);
    });

    form.addEventListener('submit', async (ev) => {
      ev.preventDefault();
      const q = input.value.trim();
      if (!q) {
        if (jellyfinMode()) jellyfin.browse();
        return;
      }
      if (jellyfinMode() && !isLink(q)) {
        clearTimeout(typing);
        seq++;
        jellyfin.search(q);
        return;
      }
      if (isLink(q)) {
        send({ t: 'add', url: q });
        input.value = '';
        syncClear();
        close();
        toast('Wird hinzugefügt…', { timeout: 2000 });
        return;
      }
      const mine = ++seq;
      show(head(`Suche nach „${q}“`), el('div', { class: 'state' }, el('span', { class: 'spinner' }), 'Suche läuft…'));
      try {
        const res = await api(`api/search?q=${encodeURIComponent(q)}&t=${encodeURIComponent(st.mediaToken)}`);
        if (mine !== seq) return;
        const hits = res.results || [];
        show(head(`Ergebnisse für „${q}“`),
          hits.length ? el('ul', {}, hits.map(hitRow)) : el('div', { class: 'state muted' }, 'Nichts gefunden.'));
        sync();
      } catch (e) {
        if (mine !== seq) return;
        show(head(`Suche nach „${q}“`), el('div', { class: 'state error' }, icon('warning'), e.message));
      }
    });
    return {
      wrap, input, sync,
      started(video) { if (results.pending.delete(baseVideo(video))) sync(); },
      /** Only site admins with a connected Jellyfin get `true` from the server. */
      setJellyfin(on) {
        if (jellyfinOn === on) return;
        jellyfinOn = on;
        toggle.classList.toggle('hidden', !on);
        setSource(source, false);
      },
      resetPending() { results.pending.clear(); sync(); },
    };
  }

  // ---------- chat ----------

  function emoteImg(e, zw) {
    return el('img', { class: zw ? 'emote zw' : 'emote', src: `emote/${e.id}`, alt: e.name, title: e.name, loading: 'lazy' });
  }

  /** Message text with 7TV emotes as pictures; zero-width emotes sit on top of the one before. */
  function richText(text) {
    const out = [];
    for (const part of stackZeroWidth(tokenize(text, st.emotes))) {
      if (part.t === 'text') {
        for (const bit of splitTimes(part.v)) {
          if (bit.t === 'time' && st.current) {
            out.push(el('button', {
              type: 'button', class: 'timecode', title: `Zu ${bit.v} springen`,
              onclick: () => send({ t: 'seek', pos: bit.sec }),
            }, bit.v));
          } else out.push(document.createTextNode(bit.v));
        }
      } else if (part.t === 'stack') {
        out.push(el('span', { class: 'emote-stack' }, emoteImg(part.base, false), ...part.over.map((p) => emoteImg(p, true))));
      } else {
        out.push(emoteImg(part, false));
      }
    }
    return out;
  }

  function chatRow(line) {
    const time = new Date(line.ts * 1000).toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' });
    return el('div', { class: 'msg' },
      avatar({ name: line.from, avatar: line.avatar }),
      el('div', {},
        el('div', { class: 'msg-header' },
          el('span', { class: `who c${nameColor(line.from || '')}` }, line.from),
          el('span', { class: 'ts' }, time)),
        line.gif ? gifImage(line.gif) : richText(line.text)));
  }

  function gifImage(g) {
    return el('img', {
      class: 'chat-gif', src: g.url, width: g.width, height: g.height, alt: 'GIF', title: 'GIF über KLIPY',
      loading: 'lazy', referrerpolicy: 'no-referrer',
    });
  }

  function renderChat() {
    const list = clear(st.ui.chatList);
    if (!st.chatLines.length) list.append(el('p', { class: 'empty muted' }, 'Noch keine Nachrichten. Sag hallo!'));
    for (const line of st.chatLines) list.append(chatRow(line));
    list.scrollTop = list.scrollHeight;
  }

  function addChat(line) {
    const ui = st.ui;
    if (!st.chatLines.length) clear(ui.chatList);
    st.chatLines.push(line);
    if (st.chatLines.length > CHAT_KEEP) st.chatLines.shift();
    const atBottom = ui.chatList.scrollHeight - ui.chatList.scrollTop - ui.chatList.clientHeight < 60;
    const row = chatRow(line);
    row.classList.add('enter');
    ui.chatList.append(row);
    while (ui.chatList.children.length > CHAT_KEEP) ui.chatList.firstChild.remove();
    if (atBottom) ui.chatList.scrollTop = ui.chatList.scrollHeight;
    if (st.activeTab !== 'chat') {
      st.unread++;
      renderTabLabels();
    }
  }

  function addLog(line) {
    const list = st.ui.logList;
    const box = list.parentElement;
    const atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 60;
    const time = new Date(line.ts * 1000).toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
    list.append(el('li', { class: 'log-line enter' }, el('span', { class: 'ts' }, time), el('span', {}, line.text)));
    while (list.children.length > LOG_KEEP) list.firstChild.remove();
    if (atBottom) box.scrollTop = box.scrollHeight;
  }

  function buildPicker(input) {
    const filter = el('input', { placeholder: 'Emote suchen…', 'aria-label': 'Emote suchen', autocomplete: 'off' });
    const grid = el('div', { class: 'picker-grid' });
    const picker = el('div', { class: 'picker sheet hidden' }, filter, grid);
    const fill = () => {
      const q = filter.value.trim().toLowerCase();
      const names = st.emoteNames.filter((n) => !q || n.toLowerCase().includes(q)).slice(0, 300);
      clear(grid).append(...names.map((n) => {
        const e = st.emotes.get(n);
        return el('button', {
          type: 'button', title: n, 'aria-label': n,
          onclick: () => {
            const v = input.value;
            input.value = `${v}${v && !v.endsWith(' ') ? ' ' : ''}${n} `;
            input.focus();
          },
        }, el('img', { src: `emote/${e.id}`, alt: n, loading: 'lazy' }));
      }));
      if (!names.length) grid.append(el('p', { class: 'muted small' }, st.emoteNames.length ? 'Kein Emote gefunden.' : 'Keine Emotes verfügbar.'));
    };
    filter.addEventListener('input', fill);
    filter.addEventListener('keydown', (ev) => { if (ev.key === 'Escape') { picker.classList.add('hidden'); input.focus(); } });
    const toggle = () => {
      const open = picker.classList.toggle('hidden') === false;
      if (open) { filter.value = ''; fill(); filter.focus(); }
    };
    return { picker, toggle };
  }

  /** Tab in the chat input completes the emote name before the cursor; Tab again cycles. */
  function onChatKey(ev) {
    const input = ev.target;
    if (ev.key !== 'Tab' || ev.shiftKey || !st.emoteNames.length) {
      if (ev.key !== 'Tab') st.completion = null;
      return;
    }
    const c = st.completion;
    let state;
    if (c && c.value === input.value && c.pos === input.selectionStart) {
      state = { ...c, index: c.index + 1 };
    } else {
      const before = input.value.slice(0, input.selectionStart);
      const m = before.match(/(\S+)$/);
      if (!m) return;
      state = { start: before.length - m[1].length, prefix: m[1], index: 0, after: input.value.slice(input.selectionStart) };
    }
    const name = completeEmote(state.prefix, st.emoteNames, state.index);
    if (!name) return;
    ev.preventDefault();
    const head = `${input.value.slice(0, state.start)}${name} `;
    input.value = head + state.after.replace(/^ /, '');
    input.setSelectionRange(head.length, head.length);
    st.completion = { ...state, value: input.value, pos: head.length };
  }

  async function loadEmotes() {
    try {
      const res = await api('api/emotes');
      st.emotes = new Map((res.emotes || []).map((e) => [e.name, e]));
      st.emoteNames = [...st.emotes.keys()];
      if (st.ui) renderChat();
      if (st.player) st.player.btnReact.classList.toggle('hidden', !st.emotes.size);
    } catch { /* chat works without emotes */ }
  }

  // ---------- layout ----------

  function discordHint() {
    return st.me?.logged_in
      ? el('p', { class: 'discord-hint muted small' }, icon('discord'), st.me.room_only ? 'Mit Discord angemeldet, nur für diesen Raum. ' : 'Mit Discord angemeldet. ',
        el('button', { class: 'link', type: 'button', onclick: discordLogout }, 'Abmelden'))
      : el('p', { class: 'discord-hint muted small' }, icon('discord'),
        el('a', { href: discordLoginUrl() }, 'Mit Discord anmelden'), ' – optional, für Namen und Profilbild.');
  }

  function buildUi() {
    view = new AbortController();
    const playerRoot = el('div', { class: 'player' });
    const ui = {};
    st.ui = ui;
    ui.title = el('h1', { class: 'room-title' });
    ui.online = el('span', { class: 'badge online', title: 'Gäste im Raum' });
    ui.adminBtn = el('button', { class: 'room-admin accent', title: 'Admin', 'aria-label': 'Admin',
      'aria-haspopup': 'dialog', onclick: () => openAdmin(app) }, icon('shield'), el('span', {}, 'Admin'));
    ui.settingsBtn = el('button', { class: 'round hidden', title: 'Raumeinstellungen', 'aria-label': 'Raumeinstellungen', onclick: openSettings }, icon('settings'));
    ui.leaveBtn = el('button', { class: 'round leave', title: 'Raum verlassen', 'aria-label': 'Raum verlassen', onclick: () => changeScene(leaveRoom) },
      icon('logout'));
    ui.nowTitle = el('div', { class: 'now-title' });
    ui.nowMeta = el('div', { class: 'now-meta muted' });
    ui.search = buildSearch();
    ui.shorts = shortsBar({ start: (topic) => send({ t: 'shorts', topic }), step: stepShort, end: () => send({ t: 'shorts_end' }) });

    ui.queueList = el('ol', { class: 'queue' });
    ui.chatList = el('div', { class: 'chat-list', role: 'log', 'aria-live': 'polite' });
    ui.chatInput = el('input', { name: 'chat', maxlength: 500, placeholder: 'Nachricht…', title: 'Tab ergänzt Emote-Namen', autocomplete: 'off', 'aria-label': 'Nachricht' });
    ui.chatInput.addEventListener('keydown', onChatKey);
    const picker = buildPicker(ui.chatInput);
    const gifs = st.klipyKey ? buildGifPicker(st.klipyKey, (g) => send({ t: 'gif', ...g })) : null;
    if (gifs) gifs.onOpen = () => picker.picker.classList.add('hidden');
    const chatForm = el('form', { class: 'chat-form' },
      el('button', { type: 'button', class: 'round', title: 'Emotes', 'aria-label': 'Emotes', onclick: () => { gifs?.close(); picker.toggle(); } }, icon('smiley')),
      gifs ? el('button', { type: 'button', class: 'round', title: 'GIFs', 'aria-label': 'GIFs', onclick: gifs.toggle }, icon('gif')) : null,
      ui.chatInput,
      el('button', { type: 'submit', class: 'round primary', title: 'Senden', 'aria-label': 'Senden' }, icon('send')));
    chatForm.addEventListener('submit', (ev) => {
      ev.preventDefault();
      const text = ui.chatInput.value.trim();
      if (!text) return;
      send({ t: 'chat', text });
      ui.chatInput.value = '';
      picker.picker.classList.add('hidden');
    });
    ui.logList = el('ol', { class: 'log-list' });
    ui.memberList = el('ul', { class: 'members' });
    ui.renameInput = el('input', { name: 'rename', maxlength: MAX_NAME, autocomplete: 'nickname', 'aria-label': 'Dein Name' });
    const renameForm = el('form', { class: 'rename' },
      el('label', {}, 'Dein Name'), ui.renameInput,
      el('button', { type: 'submit', class: 'round', title: 'Namen ändern', 'aria-label': 'Namen ändern' }, icon('pencil')));
    renameForm.addEventListener('submit', (ev) => {
      ev.preventDefault();
      send({ t: 'rename', name: ui.renameInput.value });
    });
    ui.historyList = el('ul', { class: 'history' });
    ui.discordHint = discordHint();

    ui.tabs = el('nav', { class: 'tabs', role: 'tablist' }, TABS.map(tabButton));
    ui.panels = el('div', { class: 'panels' },
      el('div', { dataset: { panel: 'queue' } }, ui.queueList),
      el('div', { class: 'chat-panel', dataset: { panel: 'chat' } }, ui.chatList, picker.picker, gifs ? gifs.picker : null, chatForm),
      el('div', { dataset: { panel: 'log' } }, ui.logList),
      el('div', { dataset: { panel: 'members' } }, renameForm, ui.discordHint, ui.memberList),
      el('div', { dataset: { panel: 'history' } }, ui.historyList));

    ui.dialog = animateEscape(el('dialog', { class: 'settings' }));
    ui.kickDialog = animateEscape(el('dialog', { class: 'kick' }));

    clear(app).append(el('div', { class: 'room-layout' },
      el('header', { class: 'topbar room-bar' },
        el('div', { class: 'bar-start' }, brand(), ui.title),
        ui.search.wrap,
        el('div', { class: 'bar-end' }, ui.online, ui.settingsBtn, ui.leaveBtn)),
      el('div', { class: 'main' },
        el('section', { class: 'stage' },
          playerRoot,
          el('div', { class: 'note mint now' }, ui.nowTitle, ui.nowMeta, ui.shorts.root)),
        el('div', { class: 'side-col' }, el('aside', { class: 'side sheet' }, ui.tabs, ui.panels), footer({ compact: true })))),
    ui.dialog, ui.kickDialog);
    showTab('queue');
    // the player gets the height that the title below it leaves
    const stage = playerRoot.parentElement;
    const now = playerRoot.nextElementSibling;
    const fit = new ResizeObserver(() => stage.style.setProperty('--below', `${now.offsetHeight}px`));
    fit.observe(now);
    view.signal.addEventListener('abort', () => fit.disconnect(), { once: true });

    try {
      st.player = new Player(playerRoot);
    } catch {
      st.player = null;
      clear(playerRoot).append(el('div', { class: 'player-overlay' },
        el('p', {}, 'Dein Browser kann diese Videos leider nicht abspielen. Chat und Warteschlange funktionieren trotzdem.')));
      return;
    }
    const p = st.player;
    p.reactContent = buildReactions;
    p.btnReact.classList.toggle('hidden', !st.emotes.size);
    bindGestures(p, { active: () => !!st.shorts?.topic, step: stepShort });
    p.on('play', () => send({ t: 'play' }));
    p.on('pause', () => send({ t: 'pause' }));
    p.on('next', () => send({ t: 'next' }));
    p.on('seek', (t) => send({ t: 'seek', pos: t }));
    p.on('resync', () => {
      st.samples = [];
      startPings();
      st.sync.catchUps = 0;
      clearTimeout(resyncTimer);
      resyncTimer = setTimeout(() => syncPlayer(true, true), 1200);
    });
    // Jellyfin, every viewer picks the audio: only this player reloads, at the room's position
    p.on('audiotrack', (index) => {
      if (!st.current) return;
      // everyone waits until this player is back with the new track
      send({ t: 'audio_switch' });
      st.audioTrack = { video: st.current.video, index };
      p.loaded = null;
      syncPlayer(true);
    });
    p.on('ended', () => { if (st.current) send({ t: 'ended', video: st.current.video }); });
    p.on('canplay', () => reportState());
    p.video.addEventListener('seeked', () => reportState());
    p.on('buffering', () => reportState());
    p.video.addEventListener('playing', () => reportState());
    p.video.addEventListener('pause', () => reportState());
    p.on('error', (err) => {
      console.warn('Player-Fehler', err);
      if (err && err.severity === 2) {
        p.showOverlay(el('p', {}, `Wiedergabefehler (${err.code}).`),
          el('button', { class: 'accent', onclick: () => { p.loaded = null; syncPlayer(true); } }, icon('sync'), 'Erneut laden'));
      }
    });
    syncTimer = setInterval(() => syncPlayer(false), 500);
    document.addEventListener('rt-eggs', () => send({ t: 'egg' }), { signal: view.signal });
    document.addEventListener('keydown', onKey, { signal: view.signal });
    // Phones freeze background tabs: on return, check the socket, measure the clock again and catch up.
    const onVisible = () => {
      // a seek that spans hiding or freezing measures the pause, not the network
      st.sync.invalidate();
      if (document.visibilityState !== 'visible' || st.fatal) return;
      if (st.ws && st.ws.readyState === WebSocket.OPEN && st.welcomed) {
        // the socket may have died in the background: ask now; no answer within 6 s means reconnect
        startPings();
        lastPongAt = Math.min(lastPongAt, Date.now() - 25000);
        watchSocket(st.ws, 0);
      }
      st.samples = [];
      st.sync.catchUps = 0;
      st.sync.settledAt = -Infinity;
      syncPlayer(false);
    };
    document.addEventListener('visibilitychange', onVisible, { signal: view.signal });
    window.addEventListener('pageshow', onVisible, { signal: view.signal });
  }

  function stepShort(back) {
    if (st.current) send({ t: 'shorts_step', from: st.current.video, back });
  }

  function slideShort(video) {
    const known = st.shortsSeen.indexOf(video);
    if (known >= 0) st.shortsSeen.length = known;
    st.shortsSeen.push(video);
    st.player?.slide(known >= 0);
  }

  function renderShorts() {
    if (!st.shorts?.topic) st.shortsSeen = [];
    st.ui.shorts.render(st.shorts);
    st.player?.setPortrait(!!st.shorts?.topic);
    preloadShort();
  }

  function preloadShort() {
    const next = st.shorts?.next;
    // the current one has the connection for itself until it runs
    if (next && st.codecs && st.player?.loaded && st.player.loaded === st.current?.video) st.player.preload(next, st.codecs);
  }

  function renderAll() {
    renderShorts();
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
    st.ui.title.title = name;
    document.title = `${name} – ${appName()}`;
    st.ui.settingsBtn.classList.toggle('hidden', !st.moderator);
  }

  function renderTabLabels() {
    const counts = { queue: st.queue.length, chat: st.unread, members: st.members.length };
    for (const b of st.ui.tabs.querySelectorAll('.tab')) {
      const n = counts[b.dataset.tab];
      const badge = b.querySelector('.count');
      badge.textContent = n ? String(n) : '';
      badge.classList.toggle('hidden', !n);
      badge.classList.toggle('alert', b.dataset.tab === 'chat' && n > 0);
    }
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

  /**
   * Shows the status of a video in `slot`. Progress only moves the bar: a new button under the
   * mouse would swallow the click.
   */
  function paintMedia(slot, video) {
    const status = statusOf(video);
    if (status.state === 'downloading' && slot.dataset.state === 'downloading') {
      slot.querySelector('.progress-fill').style.width = `${percent(status)}%`;
      slot.querySelector('.progress-info').textContent = progressText(status);
      return;
    }
    slot.dataset.state = status.state;
    clear(slot).append(mediaWidget(video, status) || '');
  }

  function mediaSlot(video) {
    const slot = el('div', { class: 'media-slot', dataset: { video } });
    paintMedia(slot, video);
    return slot;
  }

  /** Not the whole list: that would end a running drag. */
  function updateQueueStatus(video) {
    for (const slot of st.ui.queueList.querySelectorAll('.media-slot')) if (slot.dataset.video === video) paintMedia(slot, video);
  }

  const percent = (status) => Math.max(0, Math.min(100, status.percent || 0));
  const progressText = (status) => `Wird heruntergeladen: ${[`${percent(status).toFixed(0)} %`, formatSpeed(status.speed),
    status.eta != null ? `noch ${formatTime(status.eta)}` : null].filter(Boolean).join(' · ')}`;

  /** Status line + buttons for a video that is not directly playable. */
  function mediaWidget(video, status) {
    switch (status.state) {
      case 'unknown':
      case 'resolving':
        return el('div', { class: 'media-status' }, el('span', { class: 'spinner' }), 'Wird vorbereitet…');
      case 'not_streamable':
      case 'failed':
        return el('div', { class: 'media-status error' },
          icon('warning'),
          el('span', { text: status.reason }),
          el('button', { class: 'small accent', onclick: () => send({ t: 'download', video }) },
            icon(status.state === 'failed' ? 'sync' : 'download'),
            status.state === 'failed' ? 'Erneut versuchen' : 'Herunterladen'));
      case 'downloading': {
        const bar = el('div', { class: 'progress-fill' });
        bar.style.width = `${percent(status)}%`;
        return el('div', { class: 'media-status' },
          el('div', { class: 'progress' }, bar),
          el('span', { class: 'small progress-info' }, progressText(status)),
          el('button', { class: 'small', onclick: () => send({ t: 'cancel_download', video }) }, icon('close'), 'Abbrechen'));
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
      ui.nowMeta.textContent = 'Such oben nach einem Video oder füge einen YouTube-Link ein.';
    } else {
      ui.nowTitle.textContent = st.current.title;
      ui.nowMeta.textContent = st.shorts?.topic ? 'Wischen, scrollen oder ↑ ↓: Alle sehen dasselbe.'
        : `${formatTime(st.current.duration)} · hinzugefügt von ${st.current.added_by}`;
    }
    if (st.player) st.player.setNotice(st.current ? waitingText(st.members, st.you, st.playback.playing) : '');
    clear(ui.online).append(icon('users'), String(st.members.length), el('span', {}, 'online'));
    if (st.player) {
      if (!st.current) {
        st.player.showOverlay(el('p', {}, 'Such oben nach einem Video, um loszulegen.'));
      } else {
        const status = statusOf(st.current.video);
        if (playable(status)) {
          const { kind } = st.player.overlay.dataset;
          if (kind !== 'play' && !(kind === 'failed' && st.loadFailed)) st.player.showOverlay();
        } else {
          const { overlay } = st.player;
          const slot = overlay.dataset.kind === 'status' && !overlay.classList.contains('hidden') && overlay.querySelector('.media-slot');
          overlay.dataset.kind = 'status';
          if (slot && slot.dataset.video === st.current.video) paintMedia(slot, st.current.video);
          else st.player.showOverlay(mediaSlot(st.current.video));
        }
      }
    }
  }

  function renderQueue() {
    if (!st.ui) return;
    const list = clear(st.ui.queueList);
    if (!st.queue.length) list.append(el('li', { class: 'empty muted' }, 'Die Warteschlange ist leer. Such oben nach Videos!'));
    st.queue.forEach((e, i) => {
      const li = el('li', { class: seen.queue.fresh(e.id) ? 'entry enter' : 'entry', draggable: 'true', dataset: { id: e.id, index: i } },
        thumb(e.video),
        el('div', { class: 'entry-body' },
          el('div', { class: 'entry-title', title: e.title }, e.title),
          el('div', { class: 'muted small' }, `${formatTime(e.duration)} · ${e.added_by}`),
          mediaSlot(e.video)),
        el('div', { class: 'entry-actions' },
          el('button', { class: 'mini accent', title: 'Jetzt abspielen', 'aria-label': 'Jetzt abspielen', onclick: () => send({ t: 'play_now', entry: e.id }) }, icon('play')),
          el('button', { class: 'mini', title: 'Entfernen', 'aria-label': 'Entfernen', onclick: () => send({ t: 'remove', entry: e.id }) }, icon('close')),
          el('button', { class: 'mini', title: 'Nach oben', 'aria-label': 'Nach oben', disabled: i === 0, onclick: () => send({ t: 'move', entry: e.id, to: i - 1 }) }, icon('up')),
          el('button', { class: 'mini', title: 'Nach unten', 'aria-label': 'Nach unten', disabled: i === st.queue.length - 1, onclick: () => send({ t: 'move', entry: e.id, to: i + 1 }) }, icon('down'))));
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

  function renderMembers() {
    if (!st.ui) return;
    const list = clear(st.ui.memberList);
    const admin = st.members.some((m) => m.id === st.you && m.admin);
    if (admin && !st.ui.adminBtn.isConnected) st.ui.online.after(st.ui.adminBtn);
    if (!admin) {
      st.ui.adminBtn.remove();
      app.querySelector('.admin-modal[open]')?.close();
    }
    if (document.activeElement !== st.ui.renameInput) st.ui.renameInput.value = st.name;
    for (const m of st.members) {
      list.append(el('li', { class: seen.members.fresh(m.id) ? 'member enter' : 'member' },
        avatar(m),
        el('div', { class: 'member-identity' },
          el('div', { class: 'member-line' },
            el('span', { class: `member-name c${nameColor(m.name)}`, title: m.name }, m.name),
            m.id === st.you ? el('span', { class: 'muted small' }, '(du)') : null),
          el('div', { class: 'member-tags' },
            m.egg && eventOn('easter') ? el('span', { class: 'egg small-egg', role: 'img', 'aria-label': 'Hat alle Ostereier gefunden', title: 'Hat alle Ostereier gefunden' }) : null,
            m.owner ? el('span', { class: 'badge owner-badge', title: 'Raumbesitzer' }, icon('crown'), 'Besitzer') : null,
            m.admin ? el('span', { class: 'badge admin-badge' }, icon('shield'), 'Admin') : null,
            st.current && m.state ? el('span', { class: `state state-${m.state}` },
              STATE_ICONS[m.state] ? icon(STATE_ICONS[m.state], m.state === 'loading' || m.state === 'buffering' ? 'spin' : '') : null,
              STATE_LABELS[m.state] || m.state) : null)),
        st.moderator && m.id !== st.you && !m.owner && !m.admin
          ? el('button', { class: 'mini danger', title: 'Rauswerfen oder bannen', 'aria-label': `${m.name} rauswerfen`, onclick: () => openKick(m) }, icon('kick')) : null));
    }
    renderTabLabels();
  }

  function renderHistory() {
    if (!st.ui) return;
    const list = clear(st.ui.historyList);
    if (!st.history.length) list.append(el('li', { class: 'empty muted' }, 'Noch nichts gesehen.'));
    for (const h of st.history) {
      list.append(el('li', { class: seen.history.fresh(`${h.video}|${h.title}`) ? 'entry enter' : 'entry' },
        thumb(h.video),
        el('div', { class: 'entry-body' },
          el('div', { class: 'entry-title', title: h.title }, h.title),
          el('div', { class: 'muted small' }, formatTime(h.duration))),
        el('button', { class: 'small', onclick: () => send({ t: 'requeue', video: h.video }) }, icon('undo'), 'Nochmal einreihen')));
    }
  }

  function openKick(m) {
    const d = st.ui.kickDialog;
    const reason = el('input', { id: 'kick-reason', maxlength: 200, autocomplete: 'off', placeholder: 'Optional' });
    const ban = el('input', { type: 'checkbox' });
    const go = el('button', { class: 'danger', type: 'submit' }, icon('kick'), 'Rauswerfen');
    ban.addEventListener('change', () => {
      clear(go).append(icon(ban.checked ? 'ban' : 'kick'), ban.checked ? 'Bannen' : 'Rauswerfen');
    });
    const form = el('form', { method: 'dialog' },
      el('h2', {}, `${m.name} rauswerfen?`),
      el('label', { for: 'kick-reason' }, 'Grund'),
      reason,
      el('p', { class: 'muted small' }, `${m.name} sieht den Grund.`),
      el('label', { class: 'check top' }, ban,
        el('span', {}, 'Bannen',
          el('small', { class: 'muted block' }, 'Kommt mit diesem Browser und diesem Discord-Konto nicht wieder rein, bis du den Bann in den Raumeinstellungen aufhebst.'))),
      el('div', { class: 'row end' },
        el('button', { class: 'ghost', type: 'button', onclick: () => closeDialog(d) }, 'Abbrechen'),
        go));
    form.addEventListener('submit', (ev) => {
      ev.preventDefault();
      send({ t: 'kick', member: m.id, reason: reason.value.trim(), ban: ban.checked });
      closeDialog(d);
    });
    clear(d).append(form);
    d.showModal();
    reason.focus();
  }

  async function patchRoom(body) {
    await api(`api/rooms/${st.room.id}`, { method: 'PATCH', body });
  }

  function roomToggle(key, title, hint) {
    const cb = el('input', { type: 'checkbox', checked: !!st.room[key] });
    cb.addEventListener('change', async () => {
      cb.disabled = true;
      try {
        await patchRoom({ [key]: cb.checked });
      } catch (e) {
        cb.checked = !cb.checked;
        toast(e.message, { kind: 'error' });
      } finally {
        cb.disabled = false;
      }
    });
    return el('label', { class: 'check top' }, cb, el('span', {}, title, el('small', { class: 'muted block' }, hint)));
  }

  function passwordSection() {
    const input = el('input', { type: 'password', maxlength: 100, autocomplete: 'new-password', 'aria-label': 'Neues Passwort', dataset: { keep: 'password' },
      placeholder: st.room.password ? 'Neues Passwort' : 'Passwort' });
    const save = async (password) => {
      try {
        await patchRoom({ password });
        // the new room settings may have rebuilt the dialog already
        for (const i of st.ui.dialog.querySelectorAll('[data-keep=password]')) i.value = '';
        toast(password ? 'Passwort gespeichert' : 'Passwort entfernt');
      } catch (e) { toast(e.message, { kind: 'error' }); }
    };
    const form = el('form', { class: 'row' }, input,
      el('button', { type: 'submit', class: 'small' }, icon('key'), 'Speichern'));
    form.addEventListener('submit', (ev) => {
      ev.preventDefault();
      if (input.value) save(input.value);
    });
    return [
      el('p', { class: 'muted small' }, st.room.password
        ? 'Dieser Raum hat ein Passwort. Wer beitritt, muss es eingeben. Du selbst nicht.'
        : 'Ohne Passwort reicht der Link oder der Joincode.'),
      form,
      st.room.password ? el('p', {}, el('button', { class: 'small ghost', onclick: () => save('') }, icon('trash'), 'Passwort entfernen')) : null,
    ];
  }

  function joinCodeSection() {
    return [
      el('p', { class: 'muted small' }, 'Mit diesem Code kommt man auf der Startseite in den Raum, auch ohne Link.'),
      el('div', { class: 'row' },
        el('code', { class: 'join-code' }, st.joinCode || '…'),
        el('button', { class: 'round', title: 'Kopieren', 'aria-label': 'Joincode kopieren',
          onclick: async () => toast(await copyText(st.joinCode) ? 'Code kopiert' : 'Kopieren fehlgeschlagen') }, icon('copy')),
        el('button', { class: 'small', onclick: async () => {
          try {
            const r = await api(`api/rooms/${st.room.id}/code`, { method: 'POST' });
            st.joinCode = r.join_code;
            renderSettings();
          } catch (e) { toast(e.message, { kind: 'error' }); }
        } }, icon('sync'), 'Code erneuern')),
    ];
  }

  function banSection() {
    if (!st.bans.length) return [el('p', { class: 'muted small' }, 'Niemand ist gebannt.')];
    return [el('ul', { class: 'bans' }, st.bans.map((b) => el('li', {},
      el('div', {},
        el('strong', {}, b.name),
        b.discord ? el('span', { class: 'muted small' }, ' · Discord') : null,
        el('div', { class: 'muted small' },
          new Date(b.at * 1000).toLocaleDateString('de-DE'), b.reason ? ` · ${b.reason}` : '')),
      el('button', { class: 'small', onclick: () => send({ t: 'unban', ban: b.id }) }, icon('undo'), 'Entbannen'))))];
  }

  function sharedToggle() {
    return roomToggle('shared', 'Für alle WatchMaster sichtbar',
      'Andere WatchMaster sehen den Raum dann auf ihrer Startseite und können über den Link beitreten. Verwalten kannst nur du ihn.');
  }

  function renderSettings() {
    if (!st.ui || !st.moderator || !st.room) return;
    keepInputs(st.ui.dialog, fillSettings);
  }

  function fillSettings() {
    const d = st.ui.dialog;
    if (!st.owner) {
      // admins in someone else's room: only the bans
      const wasOpen = d.open;
      clear(d).append(
        el('h2', {}, 'Gebannt'),
        ...banSection(),
        el('div', { class: 'row end' }, el('button', { class: 'primary', onclick: () => closeDialog(d) }, icon('check'), 'Fertig')));
      if (wasOpen && !d.open) d.showModal();
      return;
    }
    const cats = new Set(st.room.categories);
    const boxes = ALL_CATEGORIES.map((c) => {
      const cb = el('input', { type: 'checkbox', value: c, checked: cats.has(c) });
      cb.addEventListener('change', () => {
        const chosen = [...d.querySelectorAll('input[type=checkbox]:checked')].map((x) => x.value);
        send({ t: 'set_categories', categories: chosen });
      });
      return el('label', { class: 'check' }, cb, el('span', { class: 'swatch', dataset: { cat: c } }), CATEGORY_NAMES[c]);
    });
    const link = el('input', { class: 'link-field', readonly: true, value: st.invite || '', 'aria-label': 'Einladungslink', dataset: { keep: 'link' } });
    const wasOpen = d.open;
    clear(d).append(
      el('h2', {}, 'Raumeinstellungen'),
      el('h3', {}, 'Einladungslink'),
      el('div', { class: 'row' }, link,
        el('button', { class: 'round', title: 'Kopieren', 'aria-label': 'Kopieren', onclick: async () => toast(await copyText(link.value) ? 'Link kopiert' : 'Kopieren fehlgeschlagen') }, icon('copy'))),
      el('p', {}, el('button', {
        class: 'small',
        onclick: async () => {
          const ok = await confirmDialog({
            title: 'Neuen Link erzeugen?',
            text: 'Der alte Link funktioniert dann nicht mehr. Wer gerade im Raum ist, bleibt drin und bekommt den neuen Link.',
            confirm: 'Link erneuern',
            iconName: 'link',
            danger: true,
          });
          if (!ok) return;
          try {
            await api(`api/rooms/${st.room.id}/invite`, { method: 'POST' });
          } catch (e) { toast(e.message, { kind: 'error' }); }
        },
      }, icon('link'), 'Link erneuern')),
      el('h3', {}, 'Joincode'),
      ...joinCodeSection(),
      el('h3', {}, 'Sichtbarkeit'),
      roomToggle('listed', 'In der öffentlichen Raumliste zeigen',
        'Alle sehen den Raum dann auf der Startseite und können beitreten. Mit Passwort brauchen sie zusätzlich das Passwort.'),
      sharedToggle(),
      el('h3', {}, 'Passwort'),
      ...passwordSection(),
      el('h3', {}, 'Gebannt'),
      ...banSection(),
      el('h3', {}, 'SponsorBlock: automatisch überspringen'),
      el('div', { class: 'checks' }, boxes),
      el('div', { class: 'row end' }, el('button', { class: 'primary', onclick: () => closeDialog(d) }, icon('check'), 'Fertig')));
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
    else if (p.video.seeking) state = 'loading';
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
          class: 'accent big',
          // play() inside the click itself: mobile browsers only allow it during the gesture
          onclick: () => { p.overlay.dataset.kind = ''; p.showOverlay(); p.video.play().catch(() => {}); syncPlayer(true); },
        }, icon('play'), 'Zum Mitschauen klicken'));
      }
    });
  }

  let loading = null;

  /** The reaction menu: recently used emotes, a filter and the full list (no zero-width overlays). */
  function buildReactions() {
    let recent = JSON.parse(localStorage.getItem(RECENT_REACTIONS) || '[]').filter((n) => st.emotes.has(n));
    const pick = (name) => {
      send({ t: 'react', emote: name });
      recent = [name, ...recent.filter((n) => n !== name)].slice(0, 8);
      localStorage.setItem(RECENT_REACTIONS, JSON.stringify(recent));
    };
    const button = (name) => el('button', { class: 'react-btn', type: 'button', title: name, 'aria-label': name, onclick: () => pick(name) },
      el('img', { src: `emote/${st.emotes.get(name).id}`, alt: '', loading: 'lazy' }));
    const grid = el('div', { class: 'react-grid' });
    const filter = el('input', { class: 'react-filter', placeholder: 'Emote suchen…', 'aria-label': 'Emote suchen', autocomplete: 'off' });
    const fill = () => {
      const q = filter.value.trim().toLowerCase();
      const names = st.emoteNames.filter((n) => !st.emotes.get(n).zw && (!q || n.toLowerCase().includes(q))).slice(0, 120);
      clear(grid).append(...names.map(button));
      if (!names.length) grid.append(el('p', { class: 'muted small' }, 'Kein Emote gefunden'));
    };
    filter.addEventListener('input', fill);
    filter.addEventListener('keydown', (e) => {
      if (e.key !== 'Enter') return;
      e.preventDefault();
      const first = grid.querySelector('button');
      if (first) first.click();
    });
    fill();
    return el('div', { class: 'react-body' },
      recent.length ? el('div', { class: 'react-recent' }, ...recent.map(button)) : null,
      filter, grid);
  }

  /** The admin changed Jellyfin: the search toggle, and the audio menu of a playing Jellyfin video. */
  function onJellyfin(m) {
    const before = st.jellyfin;
    st.jellyfin = { enabled: m.enabled, audioPerViewer: m.audio_per_viewer };
    if (st.ui) st.ui.search.setJellyfin(m.enabled);
    if (!before || before.audioPerViewer === m.audio_per_viewer) return;
    const cur = st.current;
    if (!cur || !isJellyfin(cur.video) || !st.player || st.player.loaded !== cur.video) return;
    if (!m.audio_per_viewer && st.audioTrack) {
      // the room's track again: reload at the room's position
      st.audioTrack = null;
      st.player.loaded = null;
      syncPlayer(true);
    } else {
      loadExtras(cur.video);
    }
  }

  /** Chapters and seek-bar previews; a video without them simply shows neither. */
  async function loadExtras(video) {
    const q = () => `t=${encodeURIComponent(st.mediaToken)}`;
    try {
      const x = await api(`media/${video}/extras?${q()}`);
      if (st.player) st.player.setExtras(video, x, (n) => `media/${video}/sb/${n}?${q()}`, (lang) => `media/${video}/subs/${lang}?${q()}`);
    } catch { /* nothing to show */ }
  }

  async function ensureLoaded(retry) {
    const p = st.player;
    const cur = st.current;
    if (!cur) {
      if (!p.empty) await p.unload();
      return false;
    }
    if (p.loaded === cur.video) return true;
    if (!playable(statusOf(cur.video)) || loading?.video === cur.video) {
      if (p.loaded) p.video.pause();
      return false;
    }
    const failed = st.loadFailed?.video === cur.video ? st.loadFailed : null;
    if (failed && !retry && Date.now() < failed.next) return false;
    const mine = { video: cur.video };
    loading = mine;
    try {
      if (!st.codecs) st.codecs = await pickCodecs();
      if (st.fatal) return false;
      const start = expectedPosition(st.playback, serverNow());
      st.reported = null;
      const track = st.audioTrack && st.audioTrack.video === cur.video ? st.audioTrack.index : null;
      const ok = await p.load(cur.video, st.mediaToken, st.codecs, start, cur.duration, track);
      // a fresh video: earlier catch-up seeks say nothing about this one
      st.sync.catchUps = 0;
      st.sync.pending = null;
      if (ok) {
        st.loadFailed = null;
        if (p.overlay.dataset.kind === 'failed') { p.overlay.dataset.kind = ''; p.showOverlay(); }
      }
      if (ok && st.segVideo === cur.video) p.setSegments(st.segments, cur.duration);
      if (ok) loadExtras(cur.video);
      reportState();
      preloadShort();
      return ok && st.current && st.current.video === cur.video;
    } catch (err) {
      if (st.fatal) return false;
      console.warn('Laden fehlgeschlagen', err);
      // the view was replaced, or the room went on to another video meanwhile
      if (p !== st.player || st.current?.video !== cur.video) return false;
      const count = (failed?.count || 0) + 1;
      st.loadFailed = { video: cur.video, count, next: Date.now() + retryDelay(count) * 1000 };
      p.overlay.dataset.kind = 'failed';
      p.showOverlay(el('p', {}, 'Das Video konnte nicht geladen werden.'),
        el('button', { class: 'accent', onclick: () => syncPlayer(true, false, true) }, icon('sync'), 'Erneut versuchen'));
      return false;
    } finally {
      if (loading === mine) loading = null;
    }
  }

  async function syncPlayer(immediate, forceSeek, retry) {
    const p = st.player;
    if (!p || !st.playback || !st.welcomed) return;
    if (!(await ensureLoaded(retry)) || st.fatal || !st.welcomed || p !== st.player) return;
    const pb = st.playback;
    const v = p.video;
    const exp = expectedPosition(pb, serverNow());
    const now = Date.now();
    if (pb.playing && v.paused && !v.ended && p.overlay.dataset.kind !== 'play') tryPlay();
    if (!pb.playing && !v.paused) v.pause();
    const obs = {
      now,
      playing: pb.playing,
      paused: v.paused,
      buffering: p.shaka.isBuffering(),
      seeking: v.seeking,
      drift: v.currentTime - exp,
      rate: p.rate,
      position: v.currentTime,
      hidden: document.visibilityState === 'hidden',
      isBuffered: (t) => {
        for (let i = 0; i < v.buffered.length; i++) if (t >= v.buffered.start(i) && t + 1 <= v.buffered.end(i)) return true;
        return false;
      },
    };
    // room commands (seek, skip) land on the exact position at once; the drift loop aims ahead and backs off
    const d = forceSeek ? { kind: 'seek', lead: pb.playing ? st.sync.lead : 0, command: true } : st.sync.tick({ ...obs, immediate });
    if (d.kind === 'seek') {
      st.sync.seeked(now, d, pb.playing);
      p.setRate(1);
      v.currentTime = Math.min(exp + d.lead, pb.duration || Infinity);
      // a Short that starts over had ended, and ending pauses
      if (pb.playing && v.paused && p.overlay.dataset.kind !== 'play') tryPlay();
    } else if (d.kind === 'rate') {
      p.setRate(d.rate);
    }
    reportState();
  }

  function onKey(ev) {
    if (st.fatal) return;
    const t = ev.target;
    if (ev.ctrlKey || ev.metaKey || ev.altKey) return;
    if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable)) return;
    if (document.querySelector('dialog[open]')) return;
    if (ev.key === '/') {
      ev.preventDefault();
      st.ui.search.input.focus();
      return;
    }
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
      case 'ArrowDown':
      case 'ArrowUp':
        if (!st.shorts?.topic) return;
        ev.preventDefault();
        if (!ev.repeat) stepShort(ev.key === 'ArrowUp');
        break;
      case 'f':
        p.toggleFullscreen();
        break;
      case 'p':
        p.togglePip();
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
      const info = await connection.read(`api/join/${encodeURIComponent(st.token)}`);
      if (signal.aborted) return;
      st.roomName = info.room_name;
      st.passwordNeeded = !!info.password;
      st.klipyKey = info.klipy_key || null;
    } catch (e) {
      if (e.status === 404) {
        fatal('Raum nicht gefunden', 'Diesen Raum gibt es nicht (mehr). Frag nach einem neuen Link.');
      } else {
        fatal('Server nicht erreichbar', e.message);
      }
      return;
    }
    try {
      st.me = await connection.read(`api/me?room=${encodeURIComponent(st.token)}`);
    } catch {
      st.me = { logged_in: false };
    }
    if (signal.aborted) return;
    loadEmotes();
    if (st.me.logged_in || localStorage.getItem('rt_name')) return connect();
    nameGate();
  }

  return main();
}

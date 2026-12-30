// shaka-player wrapper with our own controls. The room decides play/pause/seek;
// the controls only emit commands ('play', 'pause', 'seek', 'next', 'resync').
import { el, clear } from './api.js';
import { formatTime } from './sync.js';
import { icon } from './icons.js';
import { hearts } from './party.js';
import { mediaUrl } from './jellyfin.js';
import { controlsHidden, storyboardTile, chapterAt, videoRatio } from './ui.js';

export const CATEGORY_COLORS = {
  sponsor: '#00d400',
  selfpromo: '#ffff00',
  interaction: '#cc00ff',
  intro: '#00ffff',
  outro: '#0202ed',
  preview: '#008fd6',
  filler: '#7300ff',
  music_offtopic: '#ff9900',
};

export const CATEGORY_NAMES = {
  sponsor: 'Sponsor',
  selfpromo: 'Eigenwerbung',
  interaction: 'Interaktionserinnerung',
  intro: 'Intro',
  outro: 'Abspann',
  preview: 'Vorschau',
  filler: 'Füllmaterial',
  music_offtopic: 'Nicht-Musik-Teil',
};

const VIDEO_TYPES = {
  av01: 'video/mp4; codecs="av01.0.08M.08"',
  vp09: 'video/webm; codecs="vp09.00.40.08"',
  avc1: 'video/mp4; codecs="avc1.640028"',
};

/**
 * Codec order for the manifest (the server takes the first family it has).
 * info: per family {supported, smooth, powerEfficient} from MediaCapabilities.
 * AV1 only ever in hardware. Desktops: then VP9 whenever supported (YouTube has more than 1080p only in VP9
 * and AV1), then H.264. Phones: hardware-decoded codecs first, software VP9 only after H.264, because it makes
 * phones stutter. Apple's WebKit gets AAC before Opus.
 */
export function orderCodecs(info, { mobile = false, apple = false, opus = false } = {}) {
  const ok = (f) => !!(info[f] && info[f].supported);
  const fast = (f) => ok(f) && info[f].powerEfficient && info[f].smooth !== false;
  const v = mobile ? ['av01', 'vp09', 'avc1'].filter(fast) : fast('av01') ? ['av01'] : [];
  for (const f of mobile ? ['avc1', 'vp09'] : ['vp09', 'avc1']) if (ok(f) && !v.includes(f)) v.push(f);
  if (!v.includes('avc1')) v.push('avc1');
  const a = opus ? (apple ? ['mp4a', 'opus'] : ['opus', 'mp4a']) : ['mp4a'];
  return { v, a };
}

function isMobile() {
  return navigator.userAgentData?.mobile ?? matchMedia('(pointer: coarse)').matches;
}

async function decodeInfo(contentType, ms) {
  try {
    if (navigator.mediaCapabilities && navigator.mediaCapabilities.decodingInfo) {
      const r = await navigator.mediaCapabilities.decodingInfo({
        type: 'media-source',
        video: { contentType, width: 1920, height: 1080, bitrate: 2500000, framerate: 30 },
      });
      return { supported: r.supported, smooth: r.smooth, powerEfficient: r.powerEfficient };
    }
  } catch { /* fall back to isTypeSupported */ }
  const supported = !!(ms && ms.isTypeSupported(contentType));
  return { supported, smooth: supported, powerEfficient: false };
}

export async function pickCodecs() {
  const ms = window.MediaSource || window.ManagedMediaSource;
  const info = {};
  for (const [family, type] of Object.entries(VIDEO_TYPES)) info[family] = await decodeInfo(type, ms);
  return orderCodecs(info, {
    mobile: isMobile(),
    apple: /Apple/.test(navigator.vendor || ''),
    opus: !!(ms && ms.isTypeSupported('audio/webm; codecs="opus"')),
  });
}

/** Quality choices only make sense with more than one height (Jellyfin streams have one). */
export function showQuality(heights, loaded) {
  return !loaded || heights.length > 1;
}

function withToken(uri, token) {
  try {
    const u = new URL(uri, document.baseURI);
    if (u.searchParams.has('t')) u.searchParams.set('t', token);
    return u.toString();
  } catch {
    return uri;
  }
}

/** True where the browser offers a picture-in-picture API for this video. */
export function pipSupported(video) {
  return !!document.pictureInPictureEnabled && !video.disablePictureInPicture && typeof video.requestPictureInPicture === 'function';
}

export class Player {
  constructor(root) {
    const shaka = window.shaka;
    shaka.polyfill.installAll();
    if (!shaka.Player.isBrowserSupported()) throw new Error('unsupported');
    this.events = new AbortController();
    this.root = root;
    this.handlers = {};
    this.token = '';
    this.duration = 0;
    this.segments = [];
    this.loaded = null;
    this.loadSeq = 0;
    /** Nothing was loaded since the last unload. */
    this.empty = true;
    this.autoMuted = false;
    this.trickRate = 1;
    this.userMuted = localStorage.getItem('rt_muted') === '1';
    this.dragging = null;
    this.lastActivity = Date.now();
    this.overControls = false;
    this.extras = { chapters: [], storyboard: null, sheetUrl: null, subtitles: [], subUrl: null };
    /** Set by the room: builds the content of the reaction menu. */
    this.reactContent = null;

    this.video = el('video', { playsinline: true, preload: 'auto' });
    this.video.volume = Number(localStorage.getItem('rt_volume') ?? 1);
    this.video.muted = this.userMuted;
    this.overlay = el('div', { class: 'player-overlay hidden' });
    this.badges = el('div', { class: 'player-badges' });
    this.notice = el('div', { class: 'player-notice hidden', role: 'status' });
    this.reactions = el('div', { class: 'reactions', 'aria-hidden': 'true' });
    this.buildControls();
    clear(root).append(this.video, this.reactions, this.badges, this.notice, this.overlay, this.controls, this.menu, this.reactMenu);

    this.shaka = new shaka.Player();
    this.ready = this.shaka.attach(this.video);
    this.shaka.configure({
      abr: { enabled: true, restrictToElementSize: true },
      streaming: {
        bufferingGoal: 30,
        // resume after a stall only with 2 s in the buffer, so a slow connection does not stall every second
        rebufferingGoal: 2,
        // phones have little memory for media buffers
        bufferBehind: isMobile() ? 10 : 30,
        retryParameters: { maxAttempts: 5, baseDelay: 500, backoffFactor: 2, timeout: 30000 },
      },
    });
    this.shaka.getNetworkingEngine().registerRequestFilter((_type, req) => {
      req.uris = req.uris.map((u) => withToken(u, this.token));
    });
    this.shaka.addEventListener('error', (e) => this.emit('error', e.detail));
    this.shaka.addEventListener('buffering', (e) => this.emit('buffering', e.buffering));
    this.shaka.addEventListener('trackschanged', () => this.updateQualities());
    this.shaka.addEventListener('variantchanged', () => this.updateQualities());
    this.shaka.addEventListener('adaptation', () => this.updateQualities());

    for (const ev of ['play', 'pause', 'timeupdate', 'durationchange', 'progress', 'volumechange']) {
      this.video.addEventListener(ev, () => this.updateUi());
    }
    this.video.addEventListener('timeupdate', () => this.applyMuteSegments());
    // the box takes the shape of the video; 'resize' also fires when the quality changes
    for (const ev of ['loadedmetadata', 'resize']) this.video.addEventListener(ev, () => this.fitVideo());
    this.video.addEventListener('ended', () => this.emit('ended'));
    this.video.addEventListener('canplay', () => this.emit('canplay'));
    document.addEventListener('fullscreenchange', () => this.updateUi(), { signal: this.events.signal });
    this.uiTimer = setInterval(() => this.updateUi(), 250);
  }

  fitVideo() {
    const { videoWidth: w, videoHeight: h } = this.video;
    if (!w || !h) return;
    const ratio = videoRatio(w, h);
    if (this.portrait && w > h) return this.setRatio(9 / 16);
    // 854x480 and 1920x1080 differ by a hair: no jump for that
    if (Math.abs(ratio / (this.ratio || 16 / 9) - 1) < 0.005) return;
    this.setRatio(ratio);
  }

  /** Shorts: the box stays upright, also between two videos and for the odd wide one. */
  setPortrait(on) {
    if (!!this.portrait === on) return;
    this.portrait = on;
    this.root.classList.toggle('shorts', on);
    if (on) this.setRatio(9 / 16);
    else this.fitVideo();
  }

  /** The new video slides in from the side it was scrolled from. */
  slide(back) {
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    this.video.animate([{ transform: `translateY(${back ? -100 : 100}%)` }, { transform: 'none' }],
      { duration: 260, easing: 'cubic-bezier(.2, .8, .3, 1)' });
  }

  setRatio(ratio) {
    this.ratio = ratio;
    this.root.style.setProperty('--ratio', ratio.toFixed(4));
  }

  destroy() {
    this.events.abort();
    clearTimeout(this.clickTimer);
    clearInterval(this.uiTimer);
    clearInterval(this.idleTimer);
    this.loadSeq++;
    this.handlers = {};
    this.video.pause();
    this.shaka.destroy().catch(() => {});
  }

  // Only fade the departing listener's audio. The volume slider and the
  // room's shared playback state stay untouched.
  fadeOut(duration) {
    clearTimeout(this.clickTimer);
    if (this.fade) return this.fade;
    const video = this.video;
    if (video.paused || video.muted || !video.volume) return;
    const initial = video.volume;
    const start = performance.now();
    this.fade = new Promise((resolve) => {
      const timer = setInterval(() => {
        const t = Math.min(1, (performance.now() - start) / duration);
        video.volume = initial * (1 - t) ** 2;
        if (t === 1 || video.paused || this.events.signal.aborted) {
          clearInterval(timer);
          resolve();
        }
      }, 16);
    });
    return this.fade;
  }

  on(name, cb) {
    (this.handlers[name] ||= []).push(cb);
  }

  emit(name, ...args) {
    for (const cb of this.handlers[name] || []) cb(...args);
  }

  buildControls() {
    this.segLayer = el('div', { class: 'seek-segs' });
    this.bufLayer = el('div', { class: 'seek-buffer' });
    this.fill = el('div', { class: 'seek-fill' });
    this.knob = el('div', { class: 'seek-knob' });
    this.chapLayer = el('div', { class: 'seek-chapters' });
    this.tipImg = el('div', { class: 'tip-img hidden' });
    this.tipChapter = el('div', { class: 'tip-chapter hidden' });
    this.tipTime = el('div', { class: 'tip-time' });
    this.tip = el('div', { class: 'seek-tip hidden' }, this.tipImg, this.tipChapter, this.tipTime);
    this.seek = el('div', { class: 'seek', role: 'slider', 'aria-label': 'Zeitleiste', tabindex: -1 },
      this.bufLayer, this.segLayer, this.fill, this.chapLayer, this.knob, this.tip);
    this.seek.addEventListener('pointerdown', (e) => this.onSeekPointer(e));
    this.seek.addEventListener('pointermove', (e) => this.showTip(e));
    this.seek.addEventListener('pointerleave', () => { if (this.dragging == null) this.tip.classList.add('hidden'); });

    const btn = (cls, title, name, onclick) => {
      const b = el('button', { class: `pbtn ${cls}`.trim(), title, 'aria-label': title, onclick }, icon(name));
      b.dataset.icon = name;
      return b;
    };
    const togglePlayback = () => this.emit(this.video.paused ? 'play' : 'pause');
    this.btnPlay = btn('play', 'Abspielen/Pause (Leertaste)', 'play', togglePlayback);
    this.btnNext = btn('', 'Nächstes Video', 'next', () => this.emit('next'));
    this.time = el('span', { class: 'time' }, '0:00 / 0:00');
    this.btnMute = btn('', 'Stumm (m)', 'volume', () => this.toggleMute());
    this.volume = el('input', { class: 'volume', type: 'range', min: 0, max: 1, step: 0.05, 'aria-label': 'Lautstärke' });
    this.volume.value = String(this.video.volume);
    this.volume.addEventListener('input', () => {
      this.video.volume = Number(this.volume.value);
      localStorage.setItem('rt_volume', this.volume.value);
      if (this.video.volume > 0 && this.userMuted) this.toggleMute();
    });
    this.btnReact = btn('hidden', 'Mit Emote reagieren', 'smiley', () => this.toggleReact());
    this.btnGear = btn('', 'Qualität und mehr', 'gear', () => this.toggleMenu());
    this.btnFull = btn('', 'Vollbild (f)', 'fullscreen', () => this.toggleFullscreen());
    // Firefox has no API for this but its own toggle on the video; that one stays allowed.
    this.btnPip = btn(pipSupported(this.video) ? '' : 'hidden', 'Bild-in-Bild (p)', 'pip', () => this.togglePip());
    this.menu = el('div', { class: 'menu hidden', role: 'menu' });
    this.reactMenu = el('div', { class: 'menu react-menu hidden', role: 'dialog', 'aria-label': 'Reaktionen' });
    this.controls = el('div', { class: 'controls' },
      this.seek,
      el('div', { class: 'ctrl-row' },
        this.btnPlay, this.btnNext, el('div', { class: 'volume-wrap' }, this.btnMute, this.volume), this.time,
        el('span', { class: 'spacer' }),
        this.btnReact, this.btnGear, this.btnPip, this.btnFull));
    this.bindVideoClicks(togglePlayback);

    this.bindActivity();
    const wake = () => this.wake();
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && (this.menuOpen || this.reactOpen)) { this.closeMenu(); this.closeReact(); return; }
      const t = e.target;
      if (!(t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA'))) wake();
    }, { signal: this.events.signal });
    document.addEventListener('pointerdown', (e) => {
      if (this.menuOpen && !this.menu.contains(e.target) && !this.btnGear.contains(e.target)) this.closeMenu();
      if (this.reactOpen && !this.reactMenu.contains(e.target) && !this.btnReact.contains(e.target)) this.closeReact();
    }, { signal: this.events.signal });
    this.idleTimer = setInterval(() => this.updateIdle(), 300);
  }

  wake() {
    this.lastActivity = Date.now();
    this.updateIdle();
  }

  /** Controls fade out while playing; any movement brings them back. Only a mouse can leave: a lifted finger does not. */
  bindActivity() {
    const wake = () => this.wake();
    for (const ev of ['pointermove', 'pointerdown', 'touchstart', 'focusin']) this.root.addEventListener(ev, wake, { passive: true });
    this.root.addEventListener('pointerleave', (e) => {
      if (e.pointerType !== 'mouse') return;
      this.lastActivity = 0;
      this.updateIdle();
    });
    this.controls.addEventListener('pointerenter', (e) => { if (e.pointerType === 'mouse') this.overControls = true; });
    this.controls.addEventListener('pointerleave', (e) => { if (e.pointerType === 'mouse') this.overControls = false; });
  }

  bindVideoClicks(togglePlayback) {
    // Let a second click enter fullscreen without pausing everyone else.
    // On touch there is no hover: a tap shows the controls, a tap on visible controls hides them.
    let dismissingMenu = false;
    let touch = false;
    let wasHidden = false;
    this.video.addEventListener('pointerdown', (e) => {
      clearTimeout(this.clickTimer);
      dismissingMenu = this.menuOpen || this.reactOpen;
      touch = e.pointerType === 'touch' || e.pointerType === 'pen';
      wasHidden = this.root.classList.contains('idle');
    });
    this.video.addEventListener('click', (event) => {
      clearTimeout(this.clickTimer);
      if (touch) {
        if (!wasHidden && !dismissingMenu && !this.video.paused) {
          this.lastActivity = 0;
          this.updateIdle();
        }
        return;
      }
      if (this.fade || dismissingMenu || event.detail > 1 || !this.loaded) return;
      const seq = this.loadSeq;
      const paused = this.video.paused;
      this.clickTimer = setTimeout(() => {
        if (this.loadSeq === seq && this.video.paused === paused) togglePlayback();
      }, 260);
    });
    this.video.addEventListener('dblclick', () => {
      clearTimeout(this.clickTimer);
      this.toggleFullscreen();
    });
  }

  get menuOpen() {
    return !this.menu.classList.contains('hidden');
  }

  get reactOpen() {
    return !this.reactMenu.classList.contains('hidden');
  }

  toggleReact() {
    if (this.reactOpen) {
      this.closeReact();
      return;
    }
    this.closeMenu();
    clear(this.reactMenu).append(...(this.reactContent ? [this.reactContent()] : []));
    this.reactMenu.classList.remove('hidden');
    const first = this.reactMenu.querySelector('input, button');
    if (first) first.focus({ preventScroll: true });
  }

  closeReact() {
    this.reactMenu.classList.add('hidden');
  }

  /** An emote that floats up over the video for a few seconds, with the sender's name. */
  react(src, label) {
    while (this.reactions.childElementCount >= 24) this.reactions.firstElementChild.remove();
    const item = el('div', { class: 'reaction' }, el('img', { src, alt: '' }), el('span', {}, label), ...hearts());
    item.style.left = `${6 + Math.random() * 82}%`;
    item.style.setProperty('--sway', `${Math.round((Math.random() * 2 - 1) * 28)}px`);
    item.addEventListener('animationend', (ev) => { if (ev.target === item) item.remove(); });
    this.reactions.append(item);
  }

  /** "Warte auf …" in the corner; empty text hides it. */
  setNotice(text) {
    if (this.notice.dataset.text === text) return;
    this.notice.dataset.text = text;
    clear(this.notice).append(...(text ? [icon('spinner', 'spin'), el('span', {}, text)] : []));
    this.notice.classList.toggle('hidden', !text);
  }

  /** Chapters and seek-bar previews of the loaded video; `sheetUrl(n)` gives the n-th sheet. */
  setExtras(video, data, sheetUrl, subUrl) {
    if (video !== this.loaded) return;
    this.extras = {
      chapters: data.chapters || [], storyboard: data.storyboard || null, sheetUrl, subtitles: data.subtitles || [], subUrl,
      audio: data.audio || [], defaultAudio: data.default_audio ?? null,
    };
    this.renderChapters();
    this.applySubtitles();
    if (this.menuOpen) this.renderMenu();
  }

  /** Shows the remembered subtitle language when this video has it. */
  applySubtitles() {
    for (const t of this.video.querySelectorAll('track')) t.remove();
    const lang = localStorage.getItem('rt_subs') || '';
    const sub = this.extras.subtitles.find((s) => s.lang === lang);
    if (!sub || !this.extras.subUrl) return;
    const track = el('track', { kind: 'subtitles', srclang: sub.lang, label: sub.name, src: this.extras.subUrl(sub.lang), default: true });
    this.video.append(track);
    const show = () => { track.track.mode = 'showing'; };
    // YouTube places captions at the left edge; centre them above our control bar
    track.addEventListener('load', () => {
      for (const cue of track.track.cues || []) {
        cue.line = -4;
        cue.align = 'center';
        cue.position = 'auto';
        cue.size = 100;
      }
      show();
    }, { once: true });
    show();
  }

  selectSubtitles(lang) {
    if (lang) localStorage.setItem('rt_subs', lang);
    else localStorage.removeItem('rt_subs');
    this.applySubtitles();
  }

  togglePip() {
    if (document.pictureInPictureElement) document.exitPictureInPicture().catch(() => {});
    else if (pipSupported(this.video)) this.video.requestPictureInPicture().catch(() => {});
  }

  renderChapters() {
    clear(this.chapLayer);
    const d = this.totalDuration();
    if (!d) return;
    for (const c of this.extras.chapters) {
      if (c.start <= 0 || c.start >= d) continue;
      const mark = el('div', { class: 'chap' });
      mark.style.left = `${(c.start / d) * 100}%`;
      this.chapLayer.append(mark);
    }
  }

  toggleMenu() {
    if (this.menuOpen) {
      this.closeMenu();
      return;
    }
    this.closeReact();
    this.renderMenu();
    this.menu.classList.remove('hidden');
    const first = this.menu.querySelector('button');
    if (first) first.focus({ preventScroll: true });
  }

  closeMenu() {
    this.menu.classList.add('hidden');
  }

  renderMenu() {
    const tracks = this.shaka.getVariantTracks();
    const heights = [...new Set(tracks.map((t) => t.height).filter(Boolean))].sort((a, b) => b - a);
    const abr = this.shaka.getConfiguration().abr.enabled;
    const active = tracks.find((t) => t.active);
    const item = (label, selected, onclick) => el('button',
      { role: 'menuitemradio', 'aria-checked': selected ? 'true' : 'false', onclick },
      label, selected ? icon('check') : null);
    const autoLabel = abr && active && active.height ? `Automatisch (${active.height}p)` : 'Automatisch';
    const quality = showQuality(heights, !!this.loaded) ? [
      el('h4', {}, 'Qualität'),
      item(autoLabel, abr, () => { this.selectQuality('auto'); this.closeMenu(); }),
      ...heights.map((h) => item(`${h}p${h >= 1080 ? ' HD' : ''}`, !abr && !!active && active.height === h,
        () => { this.selectQuality(String(h)); this.closeMenu(); })),
      heights.length ? null : el('p', { class: 'small muted menu-note' }, 'Noch kein Video geladen'),
    ] : [];
    clear(this.menu).append(...[
      ...quality,
      ...this.audioItems(item),
      ...this.subtitleItems(item),
      el('hr'),
      el('button', { role: 'menuitem', onclick: () => { this.closeMenu(); this.emit('resync'); } }, icon('sync'), 'Neu synchronisieren'),
    ].filter(Boolean));
  }

  /** Jellyfin, when every viewer picks: the audio tracks. */
  audioItems(item) {
    const tracks = this.extras.audio || [];
    if (tracks.length < 2) return [];
    const current = this.audioTrack ?? this.extras.defaultAudio;
    return [
      el('h4', {}, 'Tonspur'),
      ...tracks.map((t) => item(t.name || t.lang || `Spur ${t.index}`, current === t.index, () => {
        this.closeMenu();
        if (current !== t.index) this.emit('audiotrack', t.index);
      })),
    ];
  }

  subtitleItems(item) {
    const subs = this.extras.subtitles;
    if (!subs.length) return [];
    const current = this.video.querySelector('track')?.srclang || '';
    return [
      el('h4', {}, 'Untertitel'),
      item('Aus', !current, () => { this.selectSubtitles(''); this.closeMenu(); }),
      ...subs.map((s) => item(s.auto ? `${s.name} (automatisch)` : s.name, current === s.lang,
        () => { this.selectSubtitles(s.lang); this.closeMenu(); })),
    ];
  }

  updateIdle() {
    const hidden = controlsHidden({
      playing: !this.video.paused,
      idleMs: Date.now() - this.lastActivity,
      menuOpen: this.menuOpen || this.reactOpen,
      dragging: this.dragging != null,
      pointerOverControls: this.overControls,
    });
    this.root.classList.toggle('idle', hidden);
  }

  showTip(e) {
    const d = this.totalDuration();
    if (!d) return;
    const f = this.seekFraction(e);
    const t = f * d;
    this.tipTime.textContent = formatTime(t);
    const ch = chapterAt(this.extras.chapters, t);
    this.tipChapter.textContent = ch ? ch.title : '';
    this.tipChapter.classList.toggle('hidden', !ch || !ch.title);
    const sb = this.extras.storyboard;
    if (sb && sb.sheets > 0) {
      const tile = storyboardTile(sb, t);
      Object.assign(this.tipImg.style, {
        width: `${sb.width}px`,
        height: `${sb.height}px`,
        backgroundImage: `url("${this.extras.sheetUrl(tile.sheet)}")`,
        backgroundPosition: `-${tile.x}px -${tile.y}px`,
      });
    }
    this.tipImg.classList.toggle('hidden', !sb);
    this.tip.classList.toggle('wide', !!(sb || ch));
    // keep the tip inside the bar near both ends
    const w = this.seek.getBoundingClientRect().width;
    const half = sb ? sb.width / 2 + 8 : (ch ? 90 : 24);
    this.tip.style.left = `${Math.min(w - half, Math.max(half, f * w))}px`;
    this.tip.classList.remove('hidden');
  }

  setIcon(button, name) {
    if (button.dataset.icon === name) return;
    button.dataset.icon = name;
    button.replaceChildren(icon(name));
  }

  seekFraction(e) {
    const r = this.seek.getBoundingClientRect();
    return Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
  }

  onSeekPointer(e) {
    const d = this.totalDuration();
    if (!d) return;
    try { this.seek.setPointerCapture(e.pointerId); } catch { /* synthetic or finished pointer */ }
    this.dragging = this.seekFraction(e) * d;
    const move = (ev) => { this.dragging = this.seekFraction(ev) * d; this.showTip(ev); this.updateUi(); };
    const up = (ev) => {
      this.seek.removeEventListener('pointermove', move);
      this.seek.removeEventListener('pointerup', up);
      this.seek.removeEventListener('pointercancel', up);
      const t = this.seekFraction(ev) * d;
      this.dragging = null;
      this.tip.classList.add('hidden');
      if (ev.type === 'pointerup') this.emit('seek', t);
      this.updateUi();
    };
    this.seek.addEventListener('pointermove', move);
    this.seek.addEventListener('pointerup', up);
    this.seek.addEventListener('pointercancel', up);
    this.updateUi();
  }

  totalDuration() {
    return this.duration || (Number.isFinite(this.video.duration) ? this.video.duration : 0);
  }

  updateUi() {
    const d = this.totalDuration();
    const cur = this.dragging ?? this.video.currentTime;
    const pct = d ? Math.min(100, (cur / d) * 100) : 0;
    this.fill.style.width = `${pct}%`;
    this.knob.style.left = `${pct}%`;
    let buffered = 0;
    const b = this.video.buffered;
    for (let i = 0; i < b.length; i++) {
      if (b.start(i) <= this.video.currentTime + 0.5) buffered = Math.max(buffered, b.end(i));
    }
    this.bufLayer.style.width = d ? `${Math.min(100, (buffered / d) * 100)}%` : '0%';
    this.time.textContent = `${formatTime(cur)} / ${formatTime(d)}`;
    this.setIcon(this.btnPlay, this.video.paused ? 'play' : 'pause');
    const quiet = this.video.muted || this.video.volume === 0;
    this.setIcon(this.btnMute, quiet ? 'muted' : (this.video.volume < 0.5 ? 'volume-low' : 'volume'));
    const fs = document.fullscreenElement === this.root;
    this.setIcon(this.btnFull, fs ? 'fullscreen-exit' : 'fullscreen');
    this.root.classList.toggle('is-fullscreen', fs);
    this.btnPip.classList.toggle('active', document.pictureInPictureElement === this.video);
  }

  toggleMute() {
    this.userMuted = !this.userMuted;
    localStorage.setItem('rt_muted', this.userMuted ? '1' : '0');
    this.video.muted = this.userMuted || this.autoMuted;
    this.updateUi();
  }

  toggleFullscreen() {
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    else if (this.root.requestFullscreen) this.root.requestFullscreen().catch(() => {});
    else if (this.video.webkitEnterFullscreen) this.video.webkitEnterFullscreen();
  }

  /** SponsorBlock "mute" segments are muted locally. */
  applyMuteSegments() {
    const t = this.video.currentTime;
    const inMute = this.segments.some((s) => s.action === 'mute' && t >= s.start && t < s.end);
    if (inMute !== this.autoMuted) {
      this.autoMuted = inMute;
      this.video.muted = this.userMuted || this.autoMuted;
    }
  }

  get rate() {
    return this.trickRate;
  }

  /** Playback rate through shaka, so its own buffering control (rate 0 while stalled) stays intact. */
  setRate(r) {
    if (r === this.trickRate) return;
    this.trickRate = r;
    if (r === 1) this.shaka.cancelTrickPlay();
    else this.shaka.trickPlay(r, false);
  }

  setSegments(segs, duration) {
    this.segments = segs || [];
    if (duration) this.duration = duration;
    clear(this.segLayer);
    clear(this.badges);
    const d = this.totalDuration();
    for (const s of this.segments) {
      if (s.action === 'full') {
        this.badges.append(el('span', { class: 'badge full' }, `Ganzes Video: ${CATEGORY_NAMES[s.category] || s.category}`));
        continue;
      }
      if (!d || s.end <= s.start) continue;
      const seg = el('div', { class: 'seg', title: CATEGORY_NAMES[s.category] || s.category });
      seg.style.left = `${(s.start / d) * 100}%`;
      seg.style.width = `${Math.max(0.3, ((s.end - s.start) / d) * 100)}%`;
      seg.style.background = CATEGORY_COLORS[s.category] || '#888';
      this.segLayer.append(seg);
    }
    this.renderChapters();
  }

  showOverlay(...content) {
    clear(this.overlay).append(...content);
    this.overlay.classList.toggle('hidden', content.length === 0);
  }

  /** `track`: the viewer's Jellyfin audio track, if they picked one. */
  async load(videoId, token, codecs, start, duration, track = null) {
    const seq = ++this.loadSeq;
    this.empty = false;
    this.token = token;
    this.duration = duration || 0;
    this.loaded = null;
    this.extras = { chapters: [], storyboard: null, sheetUrl: null, subtitles: [], subUrl: null };
    this.renderChapters();
    this.applySubtitles();
    await this.ready;
    if (seq !== this.loadSeq) return false;
    this.audioTrack = track;
    const ahead = this.ahead;
    this.ahead = null;
    const manager = ahead?.video === videoId ? await ahead.manager : null;
    if (seq !== this.loadSeq) {
      manager?.destroy();
      return false;
    }
    if (!manager) this.dropAhead(ahead);
    const url = new URL(mediaUrl(videoId, { token, codecs, track }), document.baseURI).toString();
    await this.shaka.load(manager || url, start || 0);
    if (seq !== this.loadSeq) return false;
    this.loaded = videoId;
    this.updateQualities();
    return true;
  }

  /** Fetches the manifest and the first seconds of a video that probably comes next. */
  preload(video, codecs) {
    if (this.ahead?.video === video || this.loaded === video) return;
    this.dropAhead(this.ahead);
    const url = new URL(mediaUrl(video, { token: this.token, codecs, track: null }), document.baseURI).toString();
    this.ahead = { video, manager: this.shaka.preload(url, 0).catch(() => null) };
  }

  dropAhead(ahead) {
    if (ahead === this.ahead) this.ahead = null;
    ahead?.manager.then((m) => m?.destroy());
  }

  async unload() {
    this.dropAhead(this.ahead);
    this.loadSeq++;
    this.empty = true;
    this.setRatio(this.portrait ? 9 / 16 : 16 / 9);
    this.loaded = null;
    this.closeReact();
    this.trickRate = 1;
    this.duration = 0;
    this.setSegments([], 0);
    this.extras = { chapters: [], storyboard: null, sheetUrl: null, subtitles: [], subUrl: null };
    this.renderChapters();
    this.applySubtitles();
    try { await this.shaka.unload(); } catch { /* ignore */ }
    this.updateUi();
  }

  updateQualities() {
    if (this.menuOpen) this.renderMenu();
  }

  selectQuality(v) {
    if (v === 'auto') {
      this.shaka.configure({ abr: { enabled: true } });
    } else {
      const h = Number(v);
      const best = this.shaka.getVariantTracks()
        .filter((t) => t.height === h)
        .sort((a, b) => b.bandwidth - a.bandwidth)[0];
      if (best) {
        this.shaka.configure({ abr: { enabled: false } });
        this.shaka.selectVariantTrack(best, true);
      }
    }
    this.updateQualities();
  }
}

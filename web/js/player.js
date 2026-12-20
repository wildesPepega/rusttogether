// shaka-player wrapper with our own controls. The room decides play/pause/seek;
// the controls only emit commands ('play', 'pause', 'seek', 'next', 'resync').
import { el, clear } from './api.js';
import { formatTime } from './sync.js';

const shaka = window.shaka;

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

/** Codec order for the manifest: AV1 only with hardware decoding, then VP9, then H.264. */
export async function pickCodecs() {
  const v = [];
  try {
    if (navigator.mediaCapabilities && navigator.mediaCapabilities.decodingInfo) {
      const r = await navigator.mediaCapabilities.decodingInfo({
        type: 'media-source',
        video: {
          contentType: 'video/mp4; codecs="av01.0.08M.08"',
          width: 1920, height: 1080, bitrate: 2500000, framerate: 30,
        },
      });
      if (r.supported && r.powerEfficient) v.push('av01');
    }
  } catch { /* no AV1 */ }
  const ms = window.MediaSource || window.ManagedMediaSource;
  if (ms && ms.isTypeSupported('video/webm; codecs="vp9"')) v.push('vp09');
  v.push('avc1');
  const a = [];
  if (ms && ms.isTypeSupported('audio/webm; codecs="opus"')) a.push('opus');
  a.push('mp4a');
  return { v, a };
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

export class Player {
  constructor(root) {
    this.root = root;
    this.handlers = {};
    this.token = '';
    this.duration = 0;
    this.segments = [];
    this.loaded = null;
    this.loadSeq = 0;
    this.autoMuted = false;
    this.trickRate = 1;
    this.userMuted = localStorage.getItem('rt_muted') === '1';
    this.dragging = null;

    this.video = el('video', { playsinline: true, preload: 'auto' });
    this.video.volume = Number(localStorage.getItem('rt_volume') ?? 1);
    this.video.muted = this.userMuted;
    this.overlay = el('div', { class: 'player-overlay hidden' });
    this.badges = el('div', { class: 'player-badges' });
    this.buildControls();
    clear(root).append(this.video, this.badges, this.overlay, this.controls);

    shaka.polyfill.installAll();
    this.supported = shaka.Player.isBrowserSupported();
    this.shaka = new shaka.Player();
    this.ready = this.shaka.attach(this.video);
    this.shaka.configure({
      abr: { enabled: true, restrictToElementSize: true },
      streaming: {
        bufferingGoal: 30,
        rebufferingGoal: 1,
        bufferBehind: 30,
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
    this.video.addEventListener('ended', () => this.emit('ended'));
    this.video.addEventListener('canplay', () => this.emit('canplay'));
    document.addEventListener('fullscreenchange', () => this.updateUi());
    setInterval(() => this.updateUi(), 250);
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
    this.seek = el('div', { class: 'seek', role: 'slider', 'aria-label': 'Zeitleiste', tabindex: -1 },
      this.bufLayer, this.segLayer, this.fill, this.knob);
    this.seek.addEventListener('pointerdown', (e) => this.onSeekPointer(e));

    this.btnPlay = el('button', { class: 'icon', title: 'Abspielen/Pause (Leertaste)', onclick: () => this.emit(this.video.paused ? 'play' : 'pause') }, '▶');
    this.btnNext = el('button', { class: 'icon', title: 'Nächstes Video', onclick: () => this.emit('next') }, '⏭');
    this.time = el('span', { class: 'time' }, '0:00 / 0:00');
    this.btnMute = el('button', { class: 'icon', title: 'Stumm (m)', onclick: () => this.toggleMute() }, '🔊');
    this.volume = el('input', { class: 'volume', type: 'range', min: 0, max: 1, step: 0.05, 'aria-label': 'Lautstärke' });
    this.volume.value = String(this.video.volume);
    this.volume.addEventListener('input', () => {
      this.video.volume = Number(this.volume.value);
      localStorage.setItem('rt_volume', this.volume.value);
      if (this.video.volume > 0 && this.userMuted) this.toggleMute();
    });
    this.quality = el('select', { class: 'quality', title: 'Qualität (nur für dich)' }, el('option', { value: 'auto' }, 'Auto'));
    this.quality.addEventListener('change', () => this.selectQuality(this.quality.value));
    this.btnSync = el('button', { class: 'icon', title: 'Neu synchronisieren', onclick: () => this.emit('resync') }, '⟳');
    this.btnFull = el('button', { class: 'icon', title: 'Vollbild (f)', onclick: () => this.toggleFullscreen() }, '⛶');
    this.controls = el('div', { class: 'controls' },
      this.seek,
      el('div', { class: 'ctrl-row' },
        this.btnPlay, this.btnNext, this.time,
        el('span', { class: 'spacer' }),
        this.btnMute, this.volume, this.quality, this.btnSync, this.btnFull));
    this.root.addEventListener('dblclick', (e) => {
      if (e.target === this.video) this.toggleFullscreen();
    });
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
    const move = (ev) => { this.dragging = this.seekFraction(ev) * d; this.updateUi(); };
    const up = (ev) => {
      this.seek.removeEventListener('pointermove', move);
      this.seek.removeEventListener('pointerup', up);
      this.seek.removeEventListener('pointercancel', up);
      const t = this.seekFraction(ev) * d;
      this.dragging = null;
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
    this.btnPlay.textContent = this.video.paused ? '▶' : '⏸';
    this.btnMute.textContent = this.video.muted || this.video.volume === 0 ? '🔇' : '🔊';
    this.root.classList.toggle('is-fullscreen', document.fullscreenElement === this.root);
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
  }

  showOverlay(...content) {
    clear(this.overlay).append(...content);
    this.overlay.classList.toggle('hidden', content.length === 0);
  }

  async load(videoId, token, codecs, start, duration) {
    const seq = ++this.loadSeq;
    this.token = token;
    this.duration = duration || 0;
    this.loaded = null;
    await this.ready;
    const q = new URLSearchParams({ t: token, v: codecs.v.join(','), a: codecs.a.join(',') });
    const url = new URL(`media/${videoId}/manifest.mpd?${q}`, document.baseURI).toString();
    await this.shaka.load(url, start || 0);
    if (seq !== this.loadSeq) return false;
    this.loaded = videoId;
    this.updateQualities();
    return true;
  }

  async unload() {
    this.loadSeq++;
    this.loaded = null;
    this.trickRate = 1;
    this.duration = 0;
    this.setSegments([], 0);
    try { await this.shaka.unload(); } catch { /* ignore */ }
    this.updateUi();
  }

  updateQualities() {
    const tracks = this.shaka.getVariantTracks();
    const heights = [...new Set(tracks.map((t) => t.height).filter(Boolean))].sort((a, b) => b - a);
    const abr = this.shaka.getConfiguration().abr.enabled;
    const active = tracks.find((t) => t.active);
    const want = ['auto', ...heights.map(String)];
    const have = [...this.quality.options].map((o) => o.value);
    if (want.join() !== have.join()) {
      clear(this.quality).append(...want.map((v) => el('option', { value: v }, v === 'auto' ? 'Auto' : `${v}p`)));
    }
    if (abr) {
      this.quality.value = 'auto';
      this.quality.options[0].textContent = active && active.height ? `Auto (${active.height}p)` : 'Auto';
    } else if (active && active.height) {
      this.quality.value = String(active.height);
    }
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

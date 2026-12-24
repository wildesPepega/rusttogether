// Snow from 23 to 25 December: it falls behind the page, settles on cards and can be wiped off with
// the mouse. Everything is drawn on one canvas behind the content, so it never covers text or the
// video and never catches a click.
import { el } from './api.js';
import { icon } from './icons.js';

const OFF_KEY = 'rt_snow_off';
/** What snow settles on. */
const LEDGES = '.topbar, .note, .player, .side';
/** Pixels between two measuring points of a snow cap. */
const STEP = 6;
const WIPE_RADIUS = 26;
/** Pixels per second that grow back. */
const GROWTH = 0.09;
/** White alone would vanish on the light page. */
const LIGHT = { flake: '#d3e6f2', cap: '#f4faff', edge: '#6d97b3' };
const DARK = { flake: '#fff', cap: '#fff', edge: '#8fb0c4' };

/** In the visitor's own time zone. */
export function isSnowTime(date = new Date()) {
  return date.getMonth() === 11 && date.getDate() >= 23 && date.getDate() <= 25;
}

/** Highest snow at a point: gentle hills, thin towards both ends. `seed` makes ledges differ. */
export function depthAt(i, count, seed) {
  const hills = 8 + 2.4 * Math.sin(i * 0.31 + seed * 2.1) + 1.6 * Math.sin(i * 0.13 + seed * 5.3);
  return hills * Math.min(1, (Math.min(i, count - 1 - i) + 0.4) / 5);
}

/** Lets a cap grow by `amount` pixels, up to its depth. */
export function grow(cap, amount) {
  for (let i = 0; i < cap.length; i++) cap[i] = Math.min(cap[i] + amount, Math.max(0, depthAt(i, cap.length, cap.seed)));
}

/** Wipes the snow around point `at` away; returns how much was there. */
export function wipe(cap, at, radius) {
  let gone = 0;
  for (let i = Math.max(0, Math.ceil(at - radius)); i <= Math.min(cap.length - 1, at + radius); i++) {
    gone += cap[i];
    cap[i] = 0;
  }
  return gone;
}

function newCap(count, seed) {
  const cap = new Array(count).fill(0);
  cap.seed = seed;
  // it has been snowing for a while
  for (let i = 0; i < count; i++) cap[i] = Math.max(0, depthAt(i, count, seed)) * 0.6;
  return cap;
}

const isOff = () => localStorage.getItem(OFF_KEY) === '1';
let running = null;

function start() {
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const touch = matchMedia('(pointer: coarse)').matches;
  const dark = matchMedia('(prefers-color-scheme: dark)');
  const canvas = el('canvas', { class: 'snow', 'aria-hidden': 'true' });
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  document.body.prepend(canvas);
  const events = new AbortController();
  /** Snow caps by page and position: lists are rebuilt now and then and keep their snow. */
  let caps = new Map();
  let ledges = [];
  let flakes = [];
  let bits = [];
  let path = '';
  let width = 0;
  let height = 0;
  let frame;
  let lastScan = -Infinity;
  let lastDraw = 0;
  let lastLook = '';

  function resize() {
    const scale = Math.min(devicePixelRatio || 1, 1.5);
    width = innerWidth;
    height = innerHeight;
    canvas.width = Math.round(width * scale);
    canvas.height = Math.round(height * scale);
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    lastLook = '';
  }

  const newFlake = (y) => ({
    x: Math.random() * width, y, r: 1.4 + Math.random() * 2.2, speed: 22 + Math.random() * 26,
    sway: Math.random() * 6.3, lands: Math.random() < 0.3,
  });

  function scan() {
    if (path !== location.pathname) {
      path = location.pathname;
      caps = new Map();
    }
    ledges = [...document.querySelectorAll(LEDGES)].filter((node) => !node.closest('dialog')).map((node, i) => {
      const css = getComputedStyle(node);
      // tilted notes turn only their paper, which is ::before
      const turn = node.matches('.note') ? new DOMMatrix(getComputedStyle(node, '::before').transform) : null;
      return { node, key: i, radius: Math.min(parseFloat(css.borderTopLeftRadius) || 0, node.offsetHeight / 2), angle: turn ? Math.atan2(turn.b, turn.a) : 0 };
    });
  }

  /** Where the top edges are now. */
  function measure() {
    for (const l of ledges) {
      const r = l.node.getBoundingClientRect();
      l.w = r.width;
      l.h = r.height;
      l.cx = r.left + r.width / 2;
      l.cy = r.top + r.height / 2;
      l.shown = r.width > 60 && r.bottom > -20 && r.top < height + 20;
      if (!l.shown) continue;
      const count = Math.floor(r.width / STEP) + 1;
      l.cap = caps.get(l.key);
      if (l.cap?.length !== count) caps.set(l.key, l.cap = newCap(count, l.key));
    }
  }

  /** Page position to a ledge's own: x along its top edge, y above (negative) or below it. */
  function toLedge(l, x, y) {
    const cos = Math.cos(-l.angle);
    const sin = Math.sin(-l.angle);
    const dx = x - l.cx;
    const dy = y - l.cy;
    return { x: dx * cos - dy * sin + l.w / 2, y: dx * sin + dy * cos + l.h / 2 };
  }

  /** How far a rounded corner has dropped at x. */
  function drop(l, x) {
    const d = Math.min(x, l.w - x);
    return d >= l.radius ? 0 : l.radius - Math.sqrt(Math.max(0, l.radius ** 2 - (l.radius - d) ** 2));
  }

  function drawCap(l) {
    ctx.save();
    ctx.translate(l.cx, l.cy);
    ctx.rotate(l.angle);
    ctx.translate(-l.w / 2, -l.h / 2);
    const { cap } = l;
    // keep off the steep ends of round corners
    const first = Math.ceil((l.radius * 0.35) / STEP);
    const last = cap.length - 1 - first;
    for (let i = first; i <= last; i++) {
      if (cap[i] < 0.6) continue;
      const from = i;
      while (i < last && cap[i + 1] >= 0.6) i++;
      const px = (k) => k * STEP;
      const py = (k) => drop(l, px(k)) - cap[k];
      ctx.beginPath();
      ctx.moveTo(px(from) - 2, drop(l, px(from)) + 3);
      for (let k = from; k < i; k++) ctx.quadraticCurveTo(px(k), py(k), (px(k) + px(k + 1)) / 2, (py(k) + py(k + 1)) / 2);
      ctx.quadraticCurveTo(px(i), py(i), px(i) + 2, drop(l, px(i)) + 3);
      ctx.fill();
      ctx.stroke();
    }
    ctx.restore();
  }

  function dot(x, y, r) {
    ctx.beginPath();
    ctx.arc(x, y, r, 0, 6.3);
    ctx.fill();
    ctx.stroke();
  }

  function step(dt) {
    for (const l of ledges) if (l.shown) grow(l.cap, GROWTH * dt);
    // a phone playing a video needs its power for the video
    const quiet = reduced.matches || (touch && [...document.querySelectorAll('video')].some((v) => !v.paused));
    const wanted = quiet ? 0 : Math.min(touch ? 16 : 45, Math.round(width / 32));
    if (flakes.length > wanted) flakes.length = wanted;
    while (flakes.length < wanted) flakes.push(newFlake(Math.random() * height));
    flakes = flakes.map((f) => {
      f.y += f.speed * dt;
      f.sway += dt;
      f.x += Math.sin(f.sway) * 9 * dt;
      if (f.y > height + 5) return newFlake(-5);
      if (!f.lands) return f;
      for (const l of ledges) {
        if (!l.shown) continue;
        const p = toLedge(l, f.x, f.y);
        const at = Math.round(p.x / STEP);
        if (at < 0 || at >= l.cap.length || p.y < -l.cap[at] || p.y > 6) continue;
        l.cap[at] = Math.min(l.cap[at] + 1, Math.max(0, depthAt(at, l.cap.length, l.cap.seed)));
        return newFlake(-5);
      }
      return f;
    });
    bits = bits.filter((b) => {
      b.vy += 260 * dt;
      b.x += b.vx * dt;
      b.y += b.vy * dt;
      b.life -= dt;
      return b.life > 0 && b.y < height + 5;
    });
  }

  function tick(now) {
    frame = requestAnimationFrame(tick);
    if (document.fullscreenElement) return;
    if (now - lastScan > 1000) {
      lastScan = now;
      if (!isSnowTime()) return stop();
      scan();
    }
    measure();
    const look = ledges.map((l) => (l.shown ? `${l.cx},${l.cy},${l.w},${l.h}` : '')).join();
    // 30 pictures a second are enough, one if nothing falls; when the page scrolls, the snow keeps up
    const pause = flakes.length || bits.length ? 30 : 1000;
    if (look === lastLook && now - lastDraw < pause) return;
    step(Math.min(1, (now - lastDraw) / 1000));
    lastLook = look;
    lastDraw = now;
    ctx.clearRect(0, 0, width, height);
    const colors = dark.matches ? DARK : LIGHT;
    ctx.fillStyle = colors.flake;
    ctx.strokeStyle = colors.edge;
    ctx.lineWidth = 1;
    for (const f of flakes) dot(f.x, f.y, f.r);
    for (const b of bits) dot(b.x, b.y, b.r);
    ctx.fillStyle = colors.cap;
    ctx.lineWidth = 2;
    for (const l of ledges) if (l.shown) drawCap(l);
  }

  function onPointer(ev) {
    for (const l of ledges) {
      if (!l.shown || !l.cap) continue;
      const p = toLedge(l, ev.clientX, ev.clientY);
      if (p.y < -20 || p.y > 14 || p.x < -WIPE_RADIUS || p.x > l.w + WIPE_RADIUS) continue;
      const gone = wipe(l.cap, p.x / STEP, WIPE_RADIUS / STEP);
      if (gone < 1) continue;
      lastLook = '';
      if (reduced.matches) continue;
      const push = Math.max(-140, Math.min(140, (ev.movementX || 0) * 12));
      for (let i = 0; i < Math.min(4, gone / 8) && bits.length < 40; i++) {
        bits.push({ x: ev.clientX + (Math.random() - 0.5) * WIPE_RADIUS, y: ev.clientY - p.y - 6 - Math.random() * 5,
          vx: push + (Math.random() - 0.5) * 70, vy: -50 - Math.random() * 60, r: 1.2 + Math.random() * 2, life: 1.2 });
      }
    }
  }

  function stop() {
    cancelAnimationFrame(frame);
    events.abort();
    canvas.remove();
    running = null;
  }

  resize();
  window.addEventListener('resize', resize, { signal: events.signal });
  window.addEventListener('pointermove', onPointer, { signal: events.signal, passive: true });
  frame = requestAnimationFrame(tick);
  return { stop };
}

/** Starts or stops the snow to match the date and the visitor's switch. */
function update() {
  if (isSnowTime() && !isOff()) running ||= start();
  else running?.stop();
}

export function initSnow() {
  update();
  // a page left open into the 23rd
  setInterval(update, 60_000);
}

/** The switch in the footer; nothing outside the snow days. */
export function snowButton() {
  if (!isSnowTime()) return null;
  const button = el('button', { class: 'footer-icon ghost snow-switch', type: 'button', onclick: () => {
    localStorage.setItem(OFF_KEY, isOff() ? '0' : '1');
    update();
    show();
  } }, icon('snowflake'));
  const show = () => {
    const label = isOff() ? 'Schnee einschalten' : 'Schnee ausschalten';
    button.title = label;
    button.setAttribute('aria-label', label);
    button.classList.toggle('off', isOff());
  };
  show();
  return button;
}

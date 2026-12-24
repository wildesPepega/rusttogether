// One canvas behind the content for everything seasonal that moves: it never covers text or the
// video and never catches a click. Each effect is a layer:
//   step(dt, env), draw(ctx, env), pause(env) = milliseconds between two pictures, pointer(event, env)
import { el } from './api.js';
import { eventOn, onEventsChange } from './events.js';
import { snow } from './snow.js';
import { isDark } from './theme.js';
import { bats, fireworks, lights } from './scenes.js';

const LAYERS = { advent: lights, snow, newyear: fireworks, halloween: bats };
/** What snow settles on and lights hang from. */
const LEDGES = '.topbar, .note, .player, .side';

let running = null;

function start() {
  const canvas = el('canvas', { class: 'scenery', 'aria-hidden': 'true' });
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  document.body.prepend(canvas);
  const events = new AbortController();
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const env = { width: 0, height: 0, ledges: [], path: '', touch: matchMedia('(pointer: coarse)').matches, dark: false, reduced: false, quiet: false };
  const layers = new Map();
  let frame;
  let lastScan = -Infinity;
  let lastDraw = 0;
  let lastLook = '';

  function resize() {
    const scale = Math.min(devicePixelRatio || 1, 1.5);
    env.width = innerWidth;
    env.height = innerHeight;
    canvas.width = Math.round(env.width * scale);
    canvas.height = Math.round(env.height * scale);
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    lastLook = '';
  }

  function sync() {
    for (const [id, make] of Object.entries(LAYERS)) {
      if (!eventOn(id)) layers.delete(id);
      else if (!layers.has(id)) layers.set(id, make());
    }
    lastLook = '';
    return layers.size > 0;
  }

  function scan() {
    env.path = location.pathname;
    env.dark = isDark();
    env.reduced = reduced.matches;
    // a phone playing a video needs its power for the video
    env.quiet = env.touch && [...document.querySelectorAll('video')].some((v) => !v.paused);
    env.ledges = [...document.querySelectorAll(LEDGES)].filter((node) => !node.closest('dialog')).map((node, i) => {
      const css = getComputedStyle(node);
      // tilted notes turn only their paper, which is ::before
      const turn = node.matches('.note') ? new DOMMatrix(getComputedStyle(node, '::before').transform) : null;
      return { node, key: i, bar: node.matches('.topbar'), radius: Math.min(parseFloat(css.borderTopLeftRadius) || 0, node.offsetHeight / 2), angle: turn ? Math.atan2(turn.b, turn.a) : 0 };
    });
  }

  function measure() {
    for (const l of env.ledges) {
      const r = l.node.getBoundingClientRect();
      l.w = r.width;
      l.h = r.height;
      l.cx = r.left + r.width / 2;
      l.cy = r.top + r.height / 2;
      l.shown = r.width > 60 && r.bottom > -20 && r.top < env.height + 20;
    }
  }

  function tick(now) {
    frame = requestAnimationFrame(tick);
    if (document.fullscreenElement) return;
    if (now - lastScan > 1000) {
      lastScan = now;
      scan();
    }
    measure();
    const look = env.ledges.map((l) => (l.shown ? `${l.cx},${l.cy},${l.w},${l.h}` : '')).join();
    // draw only as often as something moves; when the page scrolls, everything keeps up
    const pause = Math.min(...[...layers.values()].map((l) => l.pause(env)));
    if (look === lastLook && now - lastDraw < pause) return;
    const dt = Math.min(1, (now - lastDraw) / 1000);
    lastLook = look;
    lastDraw = now;
    ctx.clearRect(0, 0, env.width, env.height);
    for (const l of layers.values()) {
      l.step(dt, env);
      l.draw(ctx, env);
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
  window.addEventListener('pointermove', (ev) => {
    for (const l of layers.values()) if (l.pointer?.(ev, env)) lastLook = '';
  }, { signal: events.signal, passive: true });
  frame = requestAnimationFrame(tick);
  return { stop, sync };
}

function update() {
  const wanted = Object.keys(LAYERS).some((id) => eventOn(id));
  if (wanted) {
    running ||= start();
    running?.sync();
  } else running?.stop();
}

export function initScenery() {
  update();
  onEventsChange(update);
  // a page left open into an event, or out of it
  setInterval(update, 30_000);
}

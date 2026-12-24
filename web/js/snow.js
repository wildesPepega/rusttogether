// Snow falls behind the page, settles on cards and can be wiped off with the mouse.
import { dot, drop, toLedge } from './shapes.js';

/** Pixels between two measuring points of a snow cap. */
const STEP = 6;
const WIPE_RADIUS = 26;
/** Pixels per second that grow back. */
const GROWTH = 0.09;
/** White alone would vanish on the light page. */
const LIGHT = { flake: '#d3e6f2', cap: '#f4faff', edge: '#6d97b3' };
const DARK = { flake: '#fff', cap: '#fff', edge: '#8fb0c4' };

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

const newFlake = (env, y) => ({
  x: Math.random() * env.width, y, r: 1.4 + Math.random() * 2.2, speed: 22 + Math.random() * 26,
  sway: Math.random() * 6.3, lands: Math.random() < 0.3,
});

function drawCap(ctx, l) {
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

/** A layer of scenery.js. */
export function snow() {
  /** Snow caps by position on the page: lists are rebuilt now and then and keep their snow. */
  let caps = new Map();
  let path = '';
  let flakes = [];
  let bits = [];

  function cover(env) {
    if (path !== env.path) {
      path = env.path;
      caps = new Map();
    }
    for (const l of env.ledges) {
      if (!l.shown) continue;
      const count = Math.floor(l.w / STEP) + 1;
      l.cap = caps.get(l.key);
      if (l.cap?.length !== count) caps.set(l.key, l.cap = newCap(count, l.key));
    }
  }

  function fall(f, dt, env) {
    f.y += f.speed * dt;
    f.sway += dt;
    f.x += Math.sin(f.sway) * 9 * dt;
    if (f.y > env.height + 5) return newFlake(env, -5);
    if (!f.lands) return f;
    for (const l of env.ledges) {
      if (!l.shown) continue;
      const p = toLedge(l, f.x, f.y);
      const at = Math.round(p.x / STEP);
      if (at < 0 || at >= l.cap.length || p.y < -l.cap[at] || p.y > 6) continue;
      l.cap[at] = Math.min(l.cap[at] + 1, Math.max(0, depthAt(at, l.cap.length, l.cap.seed)));
      return newFlake(env, -5);
    }
    return f;
  }

  return {
    pause: () => (flakes.length || bits.length ? 30 : 1000),
    step(dt, env) {
      cover(env);
      for (const l of env.ledges) if (l.shown) grow(l.cap, GROWTH * dt);
      const wanted = env.reduced || env.quiet ? 0 : Math.min(env.touch ? 16 : 45, Math.round(env.width / 32));
      if (flakes.length > wanted) flakes.length = wanted;
      while (flakes.length < wanted) flakes.push(newFlake(env, Math.random() * env.height));
      flakes = flakes.map((f) => fall(f, dt, env));
      bits = bits.filter((b) => {
        b.vy += 260 * dt;
        b.x += b.vx * dt;
        b.y += b.vy * dt;
        b.life -= dt;
        return b.life > 0 && b.y < env.height + 5;
      });
    },
    draw(ctx, env) {
      const colors = env.dark ? DARK : LIGHT;
      ctx.fillStyle = colors.flake;
      ctx.strokeStyle = colors.edge;
      ctx.lineWidth = 1;
      for (const f of [...flakes, ...bits]) dot(ctx, f.x, f.y, f.r);
      ctx.fillStyle = colors.cap;
      ctx.lineWidth = 2;
      for (const l of env.ledges) if (l.shown) drawCap(ctx, l);
    },
    pointer(ev, env) {
      let wiped = false;
      for (const l of env.ledges) {
        if (!l.shown || !l.cap) continue;
        const p = toLedge(l, ev.clientX, ev.clientY);
        if (p.y < -20 || p.y > 14 || p.x < -WIPE_RADIUS || p.x > l.w + WIPE_RADIUS) continue;
        const gone = wipe(l.cap, p.x / STEP, WIPE_RADIUS / STEP);
        if (gone < 1) continue;
        wiped = true;
        if (env.reduced) continue;
        const push = Math.max(-140, Math.min(140, (ev.movementX || 0) * 12));
        for (let i = 0; i < Math.min(4, gone / 8) && bits.length < 40; i++) {
          bits.push({ x: ev.clientX + (Math.random() - 0.5) * WIPE_RADIUS, y: ev.clientY - p.y - 6 - Math.random() * 5,
            vx: push + (Math.random() - 0.5) * 70, vy: -50 - Math.random() * 60, r: 1.2 + Math.random() * 2, life: 1.2 });
        }
      }
      return wiped;
    },
  };
}

// A small game for the wait on the "server unavailable" screen. main.js imports it up front:
// once the server is gone, nothing can be loaded any more.
import { el } from './api.js';
import { batShape } from './shapes.js';

export const W = 320;
export const H = 260;
export const GAP = 100;
const X = 70; // the bird stays here, the pillars move
const R = 11;
const PILLAR = 40;
const SPACING = 170;
const GRAVITY = 900;
const LIFT = -265;
const BEST = 'rt_flappy_best';

export function newGame(rand = Math.random) {
  const g = { state: 'ready', y: H * 0.45, vy: 0, score: 0, pillars: [], rand };
  for (let i = 0; i < 3; i++) g.pillars.push(pillar(g, W + 60 + i * SPACING));
  return g;
}

function pillar(g, x) {
  const margin = GAP / 2 + 22;
  return { x, gap: margin + g.rand() * (H - 2 * margin), passed: false };
}

export function flap(g) {
  if (g.state === 'over') return;
  g.state = 'playing';
  g.vy = LIFT;
}

/** Advances the game by `dt` seconds. */
export function step(g, dt) {
  if (g.state !== 'playing') return;
  g.vy += GRAVITY * dt;
  g.y = Math.max(R, g.y + g.vy * dt);
  const speed = 115 * (1 + Math.min(g.score, 40) / 100);
  for (const p of g.pillars) {
    p.x -= speed * dt;
    if (!p.passed && p.x + PILLAR < X - R) {
      p.passed = true;
      g.score++;
    }
  }
  if (g.pillars[0].x < -PILLAR) {
    g.pillars.shift();
    g.pillars.push(pillar(g, g.pillars.at(-1).x + SPACING));
  }
  if (g.y + R >= H || g.pillars.some((p) => hits(g.y, p))) {
    g.y = Math.min(g.y, H - R);
    g.state = 'over';
  }
}

/** Does the round bird touch the upper or lower part of this pillar? */
function hits(y, p) {
  const dx = X - Math.max(p.x, Math.min(X, p.x + PILLAR));
  const top = p.gap - GAP / 2;
  const bottom = p.gap + GAP / 2;
  const dy = y < top || y > bottom ? 0 : Math.min(y - top, bottom - y);
  return dx * dx + dy * dy < R * R;
}

function readBest() {
  try { return Number(localStorage.getItem(BEST)) || 0; } catch { return 0; }
}

/** `node` goes on the page, `stop()` ends the game and removes the key handler. */
export function flappy(look = null) {
  const scale = 3;
  const canvas = el('canvas', { class: 'flappy', width: W * scale, height: H * scale, tabindex: 0, role: 'img',
    'aria-label': 'Minispiel: Mit Tippen oder Leertaste durch die Lücken fliegen' });
  const ctx = canvas.getContext('2d');
  const events = new AbortController();
  let game = newGame();
  let best = readBest();
  let frame = 0;
  let last = 0;
  let overAt = 0;
  let theme;

  function box(x, y, w, h, r) {
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, r);
    ctx.fill();
    ctx.stroke();
  }

  function text(value, y, size) {
    ctx.font = `700 ${size}px ${theme.font}`;
    ctx.lineWidth = 5;
    ctx.strokeStyle = theme.paper;
    ctx.strokeText(value, W / 2, y);
    ctx.fillStyle = theme.ink;
    ctx.fillText(value, W / 2, y);
  }

  function wing() {
    ctx.fillStyle = theme.paper;
    box(-R - 3, game.vy < 0 ? 0 : -6, 12, 7, 4);
  }

  function bird() {
    ctx.fillStyle = theme.pin;
    box(R - 4, -2, 10, 6, 2);
    ctx.fillStyle = theme.lime;
    ctx.beginPath();
    ctx.arc(0, 0, R, 0, 7);
    ctx.fill();
    ctx.stroke();
    wing();
    ctx.fillStyle = theme.ink;
    ctx.beginPath();
    ctx.arc(4, -4, 2, 0, 7);
    ctx.fill();
  }

  /** The same round body for the game, only drawn differently. */
  const FLYERS = {
    sleigh() {
      ctx.fillStyle = '#b98a4e'; // the sack
      ctx.beginPath();
      ctx.arc(-4, -5, 8, 0, 7);
      ctx.fill();
      ctx.stroke();
      ctx.fillStyle = theme.pin;
      ctx.beginPath();
      ctx.moveTo(-15, -6);
      ctx.quadraticCurveTo(-14, 7, -6, 7);
      ctx.lineTo(9, 7);
      ctx.quadraticCurveTo(15, 5, 15, -4);
      ctx.quadraticCurveTo(9, -1, 3, -1);
      ctx.lineTo(-9, -1);
      ctx.closePath();
      ctx.fill();
      ctx.stroke();
      ctx.beginPath(); // the runner
      ctx.moveTo(-14, 12);
      ctx.lineTo(11, 12);
      ctx.quadraticCurveTo(18, 11, 17, 5);
      ctx.stroke();
    },
    bat() {
      ctx.fillStyle = theme.ink;
      batShape(ctx, 19, game.vy < 0 ? -0.7 : 0.8);
    },
    egg() {
      ctx.fillStyle = '#ffd166';
      ctx.beginPath();
      ctx.ellipse(0, 0, R + 1, R - 1.5, 0, 0, 7);
      ctx.fill();
      ctx.save();
      ctx.clip();
      ctx.fillStyle = theme.pin;
      ctx.fillRect(-4, -R, 4, 2 * R);
      ctx.fillStyle = theme.petrol;
      ctx.fillRect(4, -R, 3, 2 * R);
      ctx.restore();
      ctx.stroke();
      wing();
    },
  };

  function draw() {
    if (!theme) {
      const css = getComputedStyle(canvas);
      const color = (name) => css.getPropertyValue(`--${name}`).trim();
      theme = { ink: color('ink'), paper: color('paper'), ray: color('ray'), lime: color('lime'), petrol: color('petrol'), pin: color('pin'), font: css.fontFamily };
    }
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    ctx.textAlign = 'center';
    ctx.lineJoin = 'round';
    ctx.fillStyle = theme.ray;
    ctx.fillRect(0, 0, W, H);
    // pillars: film strips
    for (const p of game.pillars) {
      for (const [y, h] of [[-10, p.gap - GAP / 2 + 10], [p.gap + GAP / 2, H]]) {
        ctx.fillStyle = theme.petrol;
        ctx.strokeStyle = theme.ink;
        ctx.lineWidth = 3;
        box(p.x, y, PILLAR, h, 6);
        ctx.fillStyle = theme.paper;
        const from = y < 0 ? p.gap - GAP / 2 - 14 : y + 7;
        for (let q = from; q > -8 && q < H; q += y < 0 ? -15 : 15) {
          ctx.fillRect(p.x + 5, q, 6, 7);
          ctx.fillRect(p.x + PILLAR - 11, q, 6, 7);
        }
      }
    }
    ctx.save();
    ctx.translate(X, game.y);
    ctx.rotate(Math.max(-0.45, Math.min(1, game.vy / 500)));
    ctx.strokeStyle = theme.ink;
    ctx.lineWidth = 2.5;
    (FLYERS[look] || bird)();
    ctx.restore();
    if (game.state === 'playing') text(String(game.score), 36, 28);
    else if (game.state === 'ready') text('Tippen oder Leertaste', H - 40, 19);
    else {
      text(`${game.score} ${game.score === 1 ? 'Punkt' : 'Punkte'}`, H / 2 - 12, 30);
      text(`Rekord: ${best}`, H / 2 + 14, 17);
      text('Nochmal? Tippen oder Leertaste', H - 40, 16);
    }
  }

  function tick(now) {
    // after a pause (hidden tab) go on where the game was
    let dt = Math.min((now - last) / 1000, 0.1);
    last = now;
    for (; dt > 0; dt -= 1 / 120) step(game, Math.min(dt, 1 / 120));
    if (game.score > best) {
      best = game.score;
      try { localStorage.setItem(BEST, String(best)); } catch { /* private mode: no record */ }
    }
    draw();
    if (game.state === 'playing') frame = requestAnimationFrame(tick);
    else overAt = now;
  }

  function press() {
    if (events.signal.aborted) return;
    if (game.state === 'over') {
      // the last hectic tap must not start the next round
      if (performance.now() - overAt < 450) return;
      game = newGame();
    }
    const start = game.state === 'ready';
    flap(game);
    if (start) {
      // a phone held sideways shows only a part of it
      canvas.scrollIntoView({ block: 'nearest' });
      last = performance.now();
      frame = requestAnimationFrame(tick);
    }
  }

  canvas.addEventListener('pointerdown', (ev) => { if (ev.button === 0) press(); }, { signal: events.signal });
  document.addEventListener('keydown', (ev) => {
    if (ev.key !== ' ' && ev.key !== 'ArrowUp') return;
    ev.preventDefault();
    if (!ev.repeat) press();
  }, { signal: events.signal });
  // colors and font are known once the canvas is on the page
  frame = requestAnimationFrame(draw);

  return { node: canvas, stop() { events.abort(); cancelAnimationFrame(frame); } };
}

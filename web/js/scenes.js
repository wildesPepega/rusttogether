// Seasonal layers of scenery.js: Advent lights, New Year fireworks, Halloween bats.
import { clock, midnight, testedEvent } from './events.js';
import { batShape, dot } from './shapes.js';

const BULBS = ['#ff5a5f', '#ffc53d', '#45c46b', '#4aa8ff', '#c77dff'];

/** How many of the 24 lights are on. */
export const lightsOn = (date) => (date.getMonth() === 11 ? Math.min(24, date.getDate()) : 24);

/** A chain of 24 lights below the header. */
export function lights() {
  let time = 0;
  return {
    pause: (env) => (env.reduced ? 1000 : 120),
    step(dt) { time += dt; },
    draw(ctx, env) {
      const on = lightsOn(new Date());
      for (const l of env.ledges) {
        if (!l.bar || !l.shown) continue;
        const inset = Math.min(l.radius, 40);
        const gap = (l.w - 2 * inset) / 23;
        const r = Math.min(4.2, gap * 0.3);
        const x = (i) => l.cx - l.w / 2 + inset + i * gap;
        // below the header's thick lower edge, sagging between hooks every four lights
        const y = (i) => l.cy + l.h / 2 + 6 + 3.5 * Math.sin(((i % 4) / 4) * Math.PI);
        ctx.strokeStyle = env.dark ? '#9fb8a8' : '#3a5a48';
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        ctx.moveTo(x(0), y(0));
        for (let i = 1; i < 24; i++) ctx.lineTo(x(i), y(i));
        ctx.stroke();
        for (let i = 0; i < 24; i++) {
          const lit = i < on;
          const color = BULBS[i % BULBS.length];
          if (lit) {
            ctx.globalAlpha = 0.28 + (env.reduced ? 0 : 0.12 * Math.sin(time * 1.6 + i * 1.9));
            ctx.fillStyle = color;
            ctx.beginPath();
            ctx.arc(x(i), y(i) + r, r * 2.3, 0, 6.3);
            ctx.fill();
            ctx.globalAlpha = 1;
          }
          ctx.fillStyle = lit ? color : env.dark ? '#3d4a44' : '#cfd6cf';
          ctx.lineWidth = 1;
          dot(ctx, x(i), y(i) + r, r);
        }
      }
    },
  };
}

/** Seconds until the next rocket: dense for ten minutes after midnight, then now and then. */
export function rocketPause(sinceMidnight, random = Math.random()) {
  return sinceMidnight < 600_000 ? 0.4 + random : 15 + random * 15;
}

export function fireworks() {
  let rockets = [];
  let sparks = [];
  let wait = 0;
  let since = -1;
  return {
    pause: () => (rockets.length || sparks.length ? 30 : 250),
    step(dt, env) {
      since = clock() - midnight(false);
      wait -= dt;
      if (since >= 0 && wait <= 0 && !env.reduced) {
        wait = rocketPause(since) * (env.quiet ? 3 : 1);
        rockets.push({ x: env.width * (0.08 + Math.random() * 0.84), y: env.height, to: env.height * (0.08 + Math.random() * 0.4), color: BULBS[Math.floor(Math.random() * BULBS.length)] });
      }
      rockets = rockets.filter((r) => {
        r.y -= (180 + (r.y - r.to) * 1.6) * dt;
        if (r.y > r.to) return true;
        const count = env.touch ? 18 : 40;
        const power = 90 + Math.random() * 90;
        for (let i = 0; i < count; i++) {
          const angle = (i / count) * 6.283;
          const speed = power * (i % 2 ? 1 : 0.6);
          sparks.push({ x: r.x, y: r.to, vx: Math.cos(angle) * speed, vy: Math.sin(angle) * speed, life: 1.5, color: r.color });
        }
        return false;
      });
      sparks = sparks.filter((s) => {
        s.vx *= 1 - 1.3 * dt;
        s.vy = s.vy * (1 - 1.3 * dt) + 55 * dt;
        s.x += s.vx * dt;
        s.y += s.vy * dt;
        s.life -= dt;
        return s.life > 0;
      });
    },
    draw(ctx) {
      for (const r of rockets) {
        ctx.fillStyle = r.color;
        ctx.fillRect(r.x - 1.5, r.y, 3, 14);
      }
      for (const s of sparks) {
        ctx.globalAlpha = Math.min(1, s.life);
        ctx.fillStyle = s.color;
        ctx.beginPath();
        ctx.arc(s.x, s.y, 1.5 + s.life * 2, 0, 6.3);
        ctx.fill();
      }
      ctx.globalAlpha = 1;
    },
  };
}

/** One bat now and then. */
export function bats() {
  let bat = null;
  let wait = 3;
  let time = 0;
  return {
    pause: () => (bat ? 30 : 500),
    step(dt, env) {
      time += dt;
      if (env.reduced || env.quiet) { bat = null; return; }
      if (!bat) {
        wait -= dt;
        if (wait > 0) return;
        const right = Math.random() < 0.5;
        bat = { x: right ? -40 : env.width + 40, y: env.height * (0.12 + Math.random() * 0.6), v: (right ? 1 : -1) * (130 + Math.random() * 70), size: 17 + Math.random() * 9 };
      }
      bat.x += bat.v * dt;
      bat.y += Math.sin(time * 2.3) * 45 * dt;
      if (bat.x < -50 || bat.x > env.width + 50) {
        bat = null;
        wait = testedEvent() ? 4 : 25 + Math.random() * 25;
      }
    },
    draw(ctx, env) {
      if (!bat) return;
      ctx.save();
      ctx.translate(bat.x, bat.y);
      ctx.fillStyle = env.dark ? '#a48fd0' : '#4a3560';
      batShape(ctx, bat.size, Math.sin(time * 17));
      ctx.restore();
    },
  };
}

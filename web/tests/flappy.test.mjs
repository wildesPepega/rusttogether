import { test } from 'node:test';
import assert from 'node:assert/strict';
import { GAP, H, flap, newGame, step } from '../js/flappy.js';

/** Repeatable random numbers. */
function seeded(n) {
  return () => { n = (n * 16807) % 2147483647; return n / 2147483647; };
}

test('nothing moves before the first flap, then the bird falls to the ground', () => {
  const g = newGame(seeded(1));
  const y = g.y;
  step(g, 1);
  assert.deepEqual([g.state, g.y], ['ready', y]);
  flap(g);
  step(g, 1 / 60);
  assert.ok(g.y < y, 'a flap lifts the bird');
  for (let i = 0; i < 300; i++) step(g, 1 / 60);
  assert.deepEqual([g.state, g.score], ['over', 0]);
  assert.ok(g.y <= H);
});

test('the gaps can be flown through, every pillar counts once', () => {
  for (const seed of [1, 7, 42, 99, 12345]) {
    const g = newGame(seeded(seed));
    flap(g);
    let passed = 0;
    for (let i = 0; i < 60 * 60 && g.score < 30; i++) {
      const next = g.pillars.find((p) => p.x + 40 > 55);
      if (g.y > next.gap + GAP / 4 && g.vy > -50) flap(g);
      const before = g.score;
      step(g, 1 / 60);
      assert.ok(g.score - before <= 1);
      passed += g.score - before;
      assert.equal(g.state, 'playing', `seed ${seed}, ${g.score} points`);
    }
    assert.equal(passed, 30);
  }
});

test('hitting a pillar ends the game, and it stays ended', () => {
  const g = newGame(seeded(3));
  flap(g);
  g.pillars[0].x = 70;
  g.pillars[0].gap = g.y < H / 2 ? H - GAP / 2 : GAP / 2;
  step(g, 1 / 60);
  assert.equal(g.state, 'over');
  flap(g);
  step(g, 1 / 60);
  assert.equal(g.state, 'over');
});

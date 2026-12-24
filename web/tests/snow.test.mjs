import { test } from 'node:test';
import assert from 'node:assert/strict';
import { isSnowTime, depthAt, grow, wipe } from '../js/snow.js';

test('it snows from 23 to 25 December only', () => {
  const at = (...d) => isSnowTime(new Date(...d));
  assert.ok(!at(2026, 11, 22, 23, 59));
  assert.ok(at(2026, 11, 23, 0, 0));
  assert.ok(at(2027, 11, 24, 12));
  assert.ok(at(2026, 11, 25, 23, 59));
  assert.ok(!at(2026, 11, 26, 0, 0));
  assert.ok(!at(2026, 10, 24));
});

test('snow grows up to its depth, thin at the ends', () => {
  const cap = Object.assign(new Array(60).fill(0), { seed: 1 });
  for (let i = 0; i < 1000; i++) grow(cap, 1);
  cap.forEach((h, i) => assert.equal(h, depthAt(i, 60, 1)));
  assert.ok(Math.max(...cap) <= 12);
  assert.ok(cap[0] < 1.5 && cap[59] < 1.5);
});

test('wiping clears only around the pointer', () => {
  const cap = Object.assign(new Array(20).fill(5), { seed: 0 });
  assert.equal(wipe(cap, 10, 2), 25);
  assert.deepEqual(cap.slice(7, 14), [5, 0, 0, 0, 0, 0, 5]);
  assert.equal(wipe(cap, 10, 2), 0);
  assert.equal(wipe(cap, -1, 2), 10);
});

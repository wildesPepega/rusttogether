import { test } from 'node:test';
import assert from 'node:assert/strict';
import { WheelSteps, swipeStep } from '../js/shorts.js';

test('one flick on a trackpad is one step', () => {
  const w = new WheelSteps();
  const steps = [];
  for (let i = 0; i < 60; i++) steps.push(w.step(60 - i, i * 16));
  assert.deepEqual(steps.filter(Boolean), [1]);
  assert.equal(w.step(-100, 60 * 16 + 300), -1, 'after a pause the next one counts');
});

test('a mouse wheel notch is a step, a tiny move is none', () => {
  const w = new WheelSteps();
  assert.equal(w.step(100, 0), 1);
  assert.equal(w.step(8, 1000), 0);
  assert.equal(w.step(8, 2000), 0);
});

test('swipes go up and down only', () => {
  assert.equal(swipeStep(5, -120), 1);
  assert.equal(swipeStep(5, 120), -1);
  assert.equal(swipeStep(0, -20), 0);
  assert.equal(swipeStep(100, -90), 0);
});

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Player } from '../js/player.js';

function player() {
  const video = Object.assign(new EventTarget(), { paused: false, muted: false, volume: .6 });
  const menu = { classList: { contains: () => true } };
  return Object.assign(Object.create(Player.prototype), {
    events: new AbortController(), video, loaded: 'film', loadSeq: 1, menu, reactMenu: menu,
  });
}

test('a single click toggles playback, a double click only switches fullscreen', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const p = player();
  const actions = [];
  p.toggleFullscreen = () => actions.push('fullscreen');
  p.bindVideoClicks(() => actions.push('toggle'));
  const click = (detail) => {
    p.video.dispatchEvent(new Event('pointerdown'));
    p.video.dispatchEvent(Object.assign(new Event('click'), { detail }));
  };
  click(1);
  t.mock.timers.tick(500);
  click(1);
  t.mock.timers.tick(100);
  click(2);
  p.video.dispatchEvent(new Event('dblclick'));
  t.mock.timers.tick(500);
  assert.deepEqual(actions, ['toggle', 'fullscreen']);
});

test('a delayed click cannot toggle a new video or undo someone else’s pause', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const p = player();
  p.bindVideoClicks(() => assert.fail('unexpected playback command'));
  p.video.dispatchEvent(new Event('click'));
  p.loadSeq++;
  t.mock.timers.tick(500);
  p.video.dispatchEvent(new Event('click'));
  p.video.paused = true;
  t.mock.timers.tick(500);
});

test('leaving fades from the current volume to silence without pausing playback', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  const p = player();
  const fade = p.fadeOut(450);
  assert.equal(p.fadeOut(450), fade);
  for (now = 90; now <= 450; now += 90) {
    const previous = p.video.volume;
    t.mock.timers.tick(90);
    assert.ok(p.video.volume < previous);
  }
  await fade;
  assert.equal(p.video.volume, 0);
  assert.equal(p.video.paused, false);
});

test('leaving silent or paused videos needs no fade', () => {
  for (const state of [{ muted: true }, { volume: 0 }, { paused: true }]) {
    const p = player();
    Object.assign(p.video, state);
    const volume = p.video.volume;
    assert.equal(p.fadeOut(450), undefined);
    assert.equal(p.video.volume, volume);
  }
});

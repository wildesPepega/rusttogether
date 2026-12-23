import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Player, orderCodecs, showQuality } from '../js/player.js';

function classes() {
  const set = new Set();
  return { contains: (c) => set.has(c), toggle: (c, on) => (on ? set.add(c) : set.delete(c)), add: (c) => set.add(c), remove: (c) => set.delete(c) };
}

function player() {
  const video = Object.assign(new EventTarget(), { paused: false, muted: false, volume: .6 });
  const menu = { classList: { contains: () => true } };
  const root = Object.assign(new EventTarget(), { classList: classes() });
  const controls = new EventTarget();
  return Object.assign(Object.create(Player.prototype), {
    events: new AbortController(), video, loaded: 'film', loadSeq: 1, menu, reactMenu: menu, root, controls,
    lastActivity: 0, overControls: false,
  });
}

const pointer = (type, pointerType) => Object.assign(new Event(type), { pointerType });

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

test('orderCodecs: hardware decoding first, phones never pick a software VP9 or AV1', () => {
  const hw = { supported: true, smooth: true, powerEfficient: true };
  const sw = { supported: true, smooth: true, powerEfficient: false };
  const no = { supported: false, smooth: false, powerEfficient: false };
  // desktop with everything in hardware
  assert.deepEqual(orderCodecs({ av01: hw, vp09: hw, avc1: hw }, { mobile: false }).v, ['av01', 'vp09', 'avc1']);
  // desktop without VP9 hardware keeps VP9 ahead of H.264 (YouTube has more than 1080p only in VP9), AV1 only in hardware
  assert.deepEqual(orderCodecs({ av01: sw, vp09: sw, avc1: hw }, { mobile: false }).v, ['vp09', 'avc1']);
  assert.deepEqual(orderCodecs({ av01: hw, vp09: sw, avc1: hw }, { mobile: false }).v, ['av01', 'vp09', 'avc1']);
  assert.deepEqual(orderCodecs({ av01: sw, vp09: sw, avc1: sw }, { mobile: false }).v, ['vp09', 'avc1']);
  // phone: software VP9 only as the last resort
  assert.deepEqual(orderCodecs({ av01: sw, vp09: sw, avc1: hw }, { mobile: true }).v, ['avc1', 'vp09']);
  assert.deepEqual(orderCodecs({ av01: no, vp09: hw, avc1: hw }, { mobile: true }).v, ['vp09', 'avc1']);
  assert.deepEqual(orderCodecs({ av01: no, vp09: no, avc1: sw }, { mobile: true }).v, ['avc1']);
  // nothing known: H.264 always offered
  assert.deepEqual(orderCodecs({}, { mobile: true }).v, ['avc1']);
  // Apple: AAC before Opus
  assert.deepEqual(orderCodecs({}, { apple: true, opus: true }).a, ['mp4a', 'opus']);
  assert.deepEqual(orderCodecs({}, { opus: true }).a, ['opus', 'mp4a']);
  assert.deepEqual(orderCodecs({}, {}).a, ['mp4a']);
});

test('on touch a tap on the video shows or hides the controls and never pauses the room', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  t.mock.timers.setTime(100000);
  const p = player();
  p.bindActivity();
  p.bindVideoClicks(() => assert.fail('a tap must not toggle playback for everyone'));
  const tap = () => {
    p.video.dispatchEvent(pointer('pointerdown', 'touch'));
    p.root.dispatchEvent(pointer('pointerdown', 'touch'));
    p.video.dispatchEvent(pointer('pointerup', 'touch'));
    p.root.dispatchEvent(pointer('pointerleave', 'touch'));
    p.video.dispatchEvent(Object.assign(new Event('click'), { detail: 1 }));
    t.mock.timers.tick(500);
  };
  p.updateIdle();
  assert.equal(p.root.classList.contains('idle'), true, 'playing and untouched: hidden');
  tap();
  assert.equal(p.root.classList.contains('idle'), false, 'first tap shows the controls, lifting the finger keeps them');
  tap();
  assert.equal(p.root.classList.contains('idle'), true, 'second tap hides them again');
});

test('a mouse leaving the player still hides the controls at once', (t) => {
  t.mock.timers.enable({ apis: ['Date'] });
  t.mock.timers.setTime(100000);
  const p = player();
  p.bindActivity();
  p.root.dispatchEvent(pointer('pointermove', 'mouse'));
  assert.equal(p.root.classList.contains('idle'), false);
  p.root.dispatchEvent(pointer('pointerleave', 'mouse'));
  assert.equal(p.root.classList.contains('idle'), true);
});

test('the quality list only shows when there is a choice', () => {
  assert.equal(showQuality([], false), true, 'before loading: the note says so');
  assert.equal(showQuality([1080, 720], true), true);
  assert.equal(showQuality([720], true), false, 'Jellyfin: one variant');
  assert.equal(showQuality([], true), false);
});

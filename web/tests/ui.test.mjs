import { test } from 'node:test';
import assert from 'node:assert/strict';
import { isLink, formatViews, controlsHidden, storyboardTile, chapterAt, waitingText, guestAvatar, SearchQueue, Seen, routeFor, brandParts, videoRatio, retryDelay } from '../js/ui.js';

test('isLink tells links from search words', () => {
  for (const s of ['https://youtu.be/jNQXAC9IVRw', 'youtube.com/watch?v=jNQXAC9IVRw', 'www.youtube.com/playlist?list=PL1', 'm.youtube.com/shorts/abc', 'http://example.com']) {
    assert.ok(isLink(s), s);
  }
  for (const s of ['katzen video', 'jNQXAC9IVRw', 'youtube', 'was ist youtube.com eigentlich']) {
    assert.ok(!isLink(s), s);
  }
});

test('formatViews is short and German', () => {
  assert.equal(formatViews(null), '');
  assert.equal(formatViews(950), '950 Aufrufe');
  assert.equal(formatViews(1), '1 Aufruf');
  assert.equal(formatViews(12_300), '12.300 Aufrufe');
  assert.equal(formatViews(3_262_095), '3,3 Mio. Aufrufe');
  assert.equal(formatViews(2_000_000_000), '2 Mrd. Aufrufe');
});

test('controls hide only while playing and idle', () => {
  const base = { playing: true, idleMs: 3000, menuOpen: false, dragging: false, pointerInside: false };
  assert.equal(controlsHidden(base), true);
  assert.equal(controlsHidden({ ...base, idleMs: 1000 }), false);
  assert.equal(controlsHidden({ ...base, playing: false }), false);
  assert.equal(controlsHidden({ ...base, menuOpen: true }), false);
  assert.equal(controlsHidden({ ...base, dragging: true }), false);
  assert.equal(controlsHidden({ ...base, pointerOverControls: true }), false);
});

test('storyboardTile finds sheet and tile for a time', () => {
  const sb = { width: 160, height: 90, rows: 5, columns: 5, interval: 5, sheets: 2 };
  assert.deepEqual(storyboardTile(sb, 0), { sheet: 0, x: 0, y: 0 });
  assert.deepEqual(storyboardTile(sb, 12), { sheet: 0, x: 320, y: 0 });
  assert.deepEqual(storyboardTile(sb, 31), { sheet: 0, x: 160, y: 90 });
  assert.deepEqual(storyboardTile(sb, 125), { sheet: 1, x: 0, y: 0 });
  // past the end: last tile of the last sheet
  assert.deepEqual(storyboardTile(sb, 9999), { sheet: 1, x: 640, y: 360 });
  assert.deepEqual(storyboardTile(sb, -3), { sheet: 0, x: 0, y: 0 });
});

test('chapterAt picks the chapter under the pointer', () => {
  const ch = [{ start: 0, end: 8, title: 'A' }, { start: 8, end: 19, title: 'B' }];
  assert.equal(chapterAt(ch, 0).title, 'A');
  assert.equal(chapterAt(ch, 7.9).title, 'A');
  assert.equal(chapterAt(ch, 8).title, 'B');
  assert.equal(chapterAt(ch, 19).title, 'B');
  assert.equal(chapterAt(ch, 25), null);
  assert.equal(chapterAt([], 3), null);
});

test('waitingText names who holds everyone up', () => {
  const m = (id, name, state) => ({ id, name, state });
  const me = 1;
  assert.equal(waitingText([m(1, 'Ich', 'loading')], me, false), '');
  assert.equal(waitingText([m(1, 'Ich', 'ready'), m(2, 'Anna', 'loading')], me, false), 'Warte auf Anna…');
  assert.equal(waitingText([m(2, 'Anna', 'loading'), m(3, 'Bob', 'buffering')], me, false), 'Warte auf Anna und Bob…');
  const many = ['Anna', 'Bob', 'Cleo', 'Dan', 'Eva'].map((n, i) => m(i + 2, n, 'loading'));
  assert.equal(waitingText(many, me, false), 'Warte auf Anna, Bob, Cleo und 2 weitere…');
  // while playing only buffering counts; loading is someone who just joined
  assert.equal(waitingText([m(2, 'Anna', 'loading'), m(3, 'Bob', 'buffering')], me, true), 'Bob puffert gerade');
  assert.equal(waitingText([m(2, 'Anna', 'buffering'), m(3, 'Bob', 'buffering')], me, true), 'Anna und Bob puffern gerade');
  assert.equal(waitingText([m(2, 'Anna', 'playing')], me, true), '');
});

test('guestAvatar is a stable, name-dependent SVG picture', () => {
  const a = guestAvatar('Anna');
  assert.ok(a.startsWith('data:image/svg+xml,'));
  assert.equal(a, guestAvatar('Anna'));
  assert.equal(a, guestAvatar('  anna '), 'case and spaces do not matter');
  const svg = decodeURIComponent(a.slice('data:image/svg+xml,'.length));
  assert.match(svg, /^<svg xmlns="http:\/\/www.w3.org\/2000\/svg"/);
  assert.doesNotMatch(svg, /Anna|<script|on\w+=/i, 'the name never ends up in the markup');
  const names = ['Anna', 'Bob', 'Cleo', 'Dora', 'Emil', 'Fritz', 'Gina', 'Hans', 'Ida', 'Jo', 'Kim', 'Lea'];
  const variants = new Set(names.map(guestAvatar));
  assert.ok(variants.size >= 8, `only ${variants.size} different pictures`);
  const colors = new Set(names.map((n) => decodeURIComponent(guestAvatar(n)).match(/fill="(#[0-9a-f]{6})"/)[1]));
  assert.ok(colors.size >= 4, `only ${colors.size} colors`);
});

test('search hits become available when the last queued copy starts or is removed', () => {
  const results = new SearchQueue();
  results.pending.add('a');
  results.pending.add('b');
  results.update([{ video: 'a' }, { video: 'a' }]);
  assert.ok(results.has('a'));
  results.update([{ video: 'a' }]);
  assert.ok(results.has('a'));
  results.update([]);
  assert.ok(!results.has('a'));
  assert.ok(results.has('b'), 'an unrelated queue change does not cancel a pending lookup');
  results.update([{ video: 'b' }, { video: 'c' }]);
  assert.ok(results.has('c'), 'another guest can also enqueue a search hit');
  results.update([]);
  assert.ok(!results.has('b'));
  assert.ok(!results.has('c'));
});

test('Seen reports each key once', () => {
  const s = new Seen();
  assert.equal(s.fresh('a'), true);
  assert.equal(s.fresh('a'), false);
  assert.equal(s.fresh('b'), true);
  assert.equal(s.fresh(1), true);
  assert.equal(s.fresh('1'), false, 'keys compare as strings');
});

test('soft navigation stays under the configured base and leaves OAuth and external links alone', () => {
  const base = 'https://kino.test/watch/';
  const route = (path) => routeFor(new URL(path, base), new URL(base));
  assert.equal(route('./'), 'dashboard');
  assert.equal(route('admin'), 'admin');
  assert.equal(route('setup'), 'setup');
  assert.equal(route('setup?code=AB'), 'setup');
  assert.equal(route('r/Ab_C-42'), 'room');
  for (const path of ['auth/login?next=r/Ab', 'https://else.test/watch/admin', '/admin', 'r/', 'r/a/b', 'r/a%2Fb', 'api/me']) {
    assert.equal(route(path), null, path);
  }
});

test('brandParts colors the last word of a custom name', () => {
  assert.deepEqual(brandParts('rusttogether'), ['rust', 'together']);
  assert.deepEqual(brandParts('Kino'), ['Kino', '']);
  assert.deepEqual(brandParts('Paulas Kino Abend'), ['Paulas Kino ', 'Abend']);
  assert.deepEqual(brandParts(''), ['rust', 'together']);
});

test('videoRatio follows the video within limits', () => {
  assert.equal(videoRatio(0, 0), 16 / 9);
  assert.equal(videoRatio(undefined, 100), 16 / 9);
  assert.equal(videoRatio(640, 480), 4 / 3);
  assert.equal(videoRatio(1080, 1920), 9 / 16);
  assert.equal(videoRatio(5000, 100), 3);
  assert.equal(videoRatio(100, 5000), 0.42);
});

test('retryDelay backs off', () => {
  assert.deepEqual([1, 2, 3, 4, 5, 20].map(retryDelay), [5, 10, 20, 40, 60, 60]);
});

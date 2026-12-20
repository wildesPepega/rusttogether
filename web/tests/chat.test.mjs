import { test } from 'node:test';
import assert from 'node:assert/strict';
import { tokenize, stackZeroWidth, completeEmote, nameColor, splitTimes, parseKlipy } from '../js/chat.js';

const emotes = new Map([
  ['Pog', { id: 'P1', zw: false }],
  ['KEKW', { id: 'K1', zw: false }],
  ['PogU', { id: 'P2', zw: false }],
  ['SteerR', { id: 'S1', zw: true }],
]);

test('tokenize keeps text and finds emotes as whole words', () => {
  assert.deepEqual(tokenize('hallo Pog wie gehts', emotes), [
    { t: 'text', v: 'hallo ' },
    { t: 'emote', name: 'Pog', id: 'P1', zw: false },
    { t: 'text', v: ' wie gehts' },
  ]);
  assert.deepEqual(tokenize('Pogger pog Pog!', emotes), [{ t: 'text', v: 'Pogger pog Pog!' }]);
  assert.deepEqual(tokenize('KEKW SteerR', emotes), [
    { t: 'emote', name: 'KEKW', id: 'K1', zw: false },
    { t: 'text', v: ' ' },
    { t: 'emote', name: 'SteerR', id: 'S1', zw: true },
  ]);
  assert.deepEqual(tokenize('', emotes), []);
  assert.deepEqual(tokenize('toString constructor', emotes), [{ t: 'text', v: 'toString constructor' }]);
});

test('completeEmote cycles through matching names', () => {
  const names = [...emotes.keys()];
  assert.equal(completeEmote('po', names, 0), 'Pog');
  assert.equal(completeEmote('po', names, 1), 'PogU');
  assert.equal(completeEmote('po', names, 2), 'Pog');
  assert.equal(completeEmote('xyz', names, 0), null);
  assert.equal(completeEmote('', names, 0), null);
});

test('nameColor is stable and in range', () => {
  assert.equal(nameColor('Anna'), nameColor('Anna'));
  for (const n of ['Anna', 'Bob', 'x', 'Ünal']) {
    const c = nameColor(n);
    assert.ok(Number.isInteger(c) && c >= 0 && c < 10, `${n} -> ${c}`);
  }
  assert.notEqual(nameColor('Anna'), nameColor('Bob'));
});

test('zero-width emotes stack onto the emote before them, across the space', () => {
  const parts = stackZeroWidth(tokenize('wow Pog SteerR SteerR lol', emotes));
  assert.deepEqual(parts, [
    { t: 'text', v: 'wow ' },
    { t: 'stack', base: { t: 'emote', name: 'Pog', id: 'P1', zw: false }, over: [
      { t: 'emote', name: 'SteerR', id: 'S1', zw: true },
      { t: 'emote', name: 'SteerR', id: 'S1', zw: true },
    ] },
    { t: 'text', v: ' lol' },
  ]);
});

test('a zero-width emote without an emote before it stays a plain emote', () => {
  assert.deepEqual(stackZeroWidth(tokenize('SteerR hallo SteerR', emotes)), [
    { t: 'emote', name: 'SteerR', id: 'S1', zw: true },
    { t: 'text', v: ' hallo ' },
    { t: 'emote', name: 'SteerR', id: 'S1', zw: true },
  ]);
});

test('splitTimes finds video times in chat text', () => {
  assert.deepEqual(splitTimes('bei 1:23 lachen'), [
    { t: 'text', v: 'bei ' }, { t: 'time', v: '1:23', sec: 83 }, { t: 'text', v: ' lachen' },
  ]);
  assert.deepEqual(splitTimes('1:02:03'), [{ t: 'time', v: '1:02:03', sec: 3723 }]);
  assert.deepEqual(splitTimes('ab 0:05 und 12:30!'), [
    { t: 'text', v: 'ab ' }, { t: 'time', v: '0:05', sec: 5 }, { t: 'text', v: ' und ' }, { t: 'time', v: '12:30', sec: 750 }, { t: 'text', v: '!' },
  ]);
  for (const plain of ['um 18:75 Uhr', '1:2', 'v1:23', '12:345', 'abc', '1:23:4']) {
    assert.deepEqual(splitTimes(plain), [{ t: 'text', v: plain }], plain);
  }
  assert.deepEqual(splitTimes(''), []);
});

test('parseKlipy keeps KLIPY order and picks small previews and medium GIFs', () => {
  const f = (size, w) => ({ gif: { url: `https://static.klipy.com/ii/a/${size}.gif`, width: w, height: w / 2, size: 1 },
    webp: { url: `https://static.klipy.com/ii/a/${size}.webp`, width: w, height: w / 2, size: 1 } });
  const item = (slug) => ({ id: 1, slug, title: 't', type: 'gif', file: { hd: f('hd', 400), md: f('md', 220), sm: f('sm', 120), xs: f('xs', 60) } });
  const res = { result: true, data: { data: [item('b-2'), { type: 'ad', content: '<div>' }, item('a-1'), { slug: 'x', type: 'gif' }], current_page: 1, per_page: 24, has_next: true } };
  const out = parseKlipy(res);
  assert.deepEqual(out.items.map((i) => i.slug), ['b-2', 'a-1']);
  assert.equal(out.hasNext, true);
  assert.deepEqual(out.items[0].preview, { url: 'https://static.klipy.com/ii/a/sm.webp', width: 120, height: 60 });
  assert.deepEqual(out.items[0].gif, { slug: 'b-2', url: 'https://static.klipy.com/ii/a/md.gif', width: 220, height: 110 });
  // foreign hosts are dropped (the server would refuse them anyway)
  const evil = item('e');
  for (const size of Object.values(evil.file)) for (const f of Object.values(size)) f.url = f.url.replace('static.klipy.com', 'evil.example');
  assert.deepEqual(parseKlipy({ data: { data: [evil] } }).items, []);
  assert.deepEqual(parseKlipy({}).items, []);
  assert.deepEqual(parseKlipy(null).items, []);
});

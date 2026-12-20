import { test } from 'node:test';
import assert from 'node:assert/strict';
import { tokenize, stackZeroWidth, completeEmote, nameColor } from '../js/chat.js';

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

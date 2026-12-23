import { test } from 'node:test';
import assert from 'node:assert/strict';
import { updatePage } from '../js/update.js';

function page(t, build) {
  const store = new Map();
  const calls = [];
  globalThis.document = { querySelector: (q) => (q === 'meta[name="app-build"]' ? { content: build } : null) };
  globalThis.sessionStorage = { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: (k) => store.delete(k) };
  globalThis.location = { href: 'http://x/r/abc', reload: () => calls.push('reload') };
  t.mock.method(globalThis, 'fetch', async (url, o) => { calls.push(`${url} ${o.cache}`); return new Response(''); });
  t.after(() => { delete globalThis.document; delete globalThis.sessionStorage; delete globalThis.location; });
  return { calls, settle: () => new Promise((r) => setTimeout(r, 5)) };
}

test('a new build refreshes the cached page and reloads once', async (t) => {
  const { calls, settle } = page(t, 'old');
  assert.equal(updatePage('new'), true);
  await settle();
  assert.deepEqual(calls, ['http://x/r/abc reload', 'reload']);
  // still the old page (a proxy keeps it): no endless reloading
  assert.equal(updatePage('new'), false);
  await settle();
  assert.equal(calls.length, 2);
  // the next update counts again
  assert.equal(updatePage('newer'), true);
});

test('the same build, or a server that names none, changes nothing', async (t) => {
  const { calls, settle } = page(t, 'same');
  for (const b of ['same', null, undefined, '']) assert.equal(updatePage(b), false);
  await settle();
  assert.deepEqual(calls, []);
});

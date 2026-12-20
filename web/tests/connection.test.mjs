import { test } from 'node:test';
import assert from 'node:assert/strict';
import { setImmediate } from 'node:timers/promises';
import { monitorServer } from '../js/connection.js';

function setup(t, respond) {
  const page = new AbortController();
  const changes = [];
  const events = new EventTarget();
  globalThis.window = events;
  globalThis.document = new EventTarget();
  t.after(() => {
    page.abort();
    delete globalThis.window;
    delete globalThis.document;
  });
  const request = t.mock.method(globalThis, 'fetch', respond);
  const connection = monitorServer(page.signal, (offline) => changes.push(offline));
  async function check() {
    events.dispatchEvent(new Event('online'));
    await setImmediate();
  }
  return { page, changes, connection, check, request };
}

test('one outage across connection errors and proxy pages, until healthz replies ok', async (t) => {
  const { changes, check, request } = setup(t, async () => { throw new TypeError('offline'); });
  await check();
  request.mock.mockImplementation(async () => new Response('Wartung'));
  await check();
  assert.deepEqual(changes, [true]);
  request.mock.mockImplementation(async () => new Response('ok'));
  await check();
  assert.deepEqual(changes, [true, false]);
  for (const { arguments: [path, options] } of request.mock.calls) {
    assert.equal(path, 'healthz');
    assert.equal(options.cache, 'no-store');
  }
});

test('a late successful probe cannot uncover a disconnected room', async (t) => {
  let finish;
  const { connection, check, changes, request, page } = setup(t, () => new Promise((resolve) => { finish = resolve; }));
  await check();
  connection.socket(false);
  finish(new Response('ok'));
  await check();
  assert.deepEqual(changes, [true]);
  connection.socket(true);
  await check();
  assert.deepEqual(changes, [true, false]);
  assert.equal(request.mock.callCount(), 1);
  connection.socket(null);
  page.abort();
  await check();
  assert.equal(request.mock.callCount(), 1);
});

test('a failed initial read resumes when the server returns, a missing room stays missing', async (t) => {
  const { connection, changes, check, request } = setup(t, async () => new Response('', { status: 503 }));
  const pending = connection.read('api/me');
  await setImmediate();
  assert.deepEqual(changes, [true]);
  request.mock.mockImplementation(async (path) => new Response(path === 'healthz' ? 'ok' : '{"logged_in":true}'));
  await check();
  assert.deepEqual(await pending, { logged_in: true });
  request.mock.mockImplementation(async () => new Response('', { status: 404 }));
  await assert.rejects(connection.read('api/join/missing'), { status: 404 });
  assert.deepEqual(changes, [true, false]);
});

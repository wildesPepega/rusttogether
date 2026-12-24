import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EVENTS, easterSunday, inSeason, newYearMoment } from '../js/events.js';
import { countdownText, foundEggs, midnightText } from '../js/party.js';
import { lightsOn, rocketPause } from '../js/scenes.js';

const day = (id, y, m, d, h = 12) => inSeason(id, new Date(y, m - 1, d, h));

test('events run only in their season', () => {
  const edges = {
    advent: [[2026, 11, 30], [2026, 12, 1], [2026, 12, 24], [2026, 12, 25]],
    snow: [[2026, 12, 22], [2026, 12, 23], [2026, 12, 25], [2026, 12, 26]],
    valentine: [[2027, 2, 13], [2027, 2, 14], [2027, 2, 14], [2027, 2, 15]],
    april: [[2027, 3, 31], [2027, 4, 1], [2027, 4, 1], [2027, 4, 2]],
    easter: [[2027, 3, 25], [2027, 3, 26], [2027, 3, 29], [2027, 3, 30]],
    halloween: [[2026, 10, 28], [2026, 10, 29], [2026, 10, 31], [2026, 11, 1]],
  };
  for (const [id, [before, first, last, after]] of Object.entries(edges)) {
    assert.deepEqual([before, first, last, after].map((d) => day(id, ...d)), [false, true, true, false], id);
  }
  assert.ok(day('snow', 2026, 12, 25, 23) && day('snow', 2026, 12, 23, 0));
  for (const e of EVENTS) assert.ok(!day(e.id, 2026, 7, 15), e.id);
});

test('Easter Sunday', () => {
  const want = { 2024: [3, 31], 2025: [4, 20], 2026: [4, 5], 2027: [3, 28], 2038: [4, 25], 2049: [4, 18] };
  for (const [y, [m, d]] of Object.entries(want)) {
    const e = easterSunday(Number(y));
    assert.deepEqual([e.getMonth() + 1, e.getDate()], [m, d], y);
  }
});

test('New Year is at German midnight for everyone', () => {
  const at = Date.UTC(2026, 11, 31, 23);
  assert.equal(newYearMoment(new Date('2026-12-31T12:00:00Z')), at);
  assert.equal(newYearMoment(new Date('2027-01-01T12:00:00Z')), at);
  const on = (iso) => inSeason('newyear', new Date(iso));
  assert.deepEqual(['2026-12-30T22:59:00Z', '2026-12-30T23:01:00Z', '2027-01-01T22:59:00Z', '2027-01-01T23:01:00Z'].map(on), [false, true, true, false]);
});

test('countdown and greeting', () => {
  assert.equal(countdownText(5 * 3_600_000, 2027), '');
  assert.equal(countdownText(3_661_000, 2027), 'Noch 1:01:01 bis 2027');
  assert.equal(countdownText(59_100, 2027), 'Noch 1:00 bis 2027');
  assert.equal(countdownText(0, 2027), '');
  assert.equal(midnightText(10_001, 2027), '');
  assert.equal(midnightText(9_500, 2027), '10');
  assert.equal(midnightText(1, 2027), '1');
  assert.equal(midnightText(-10, 2027), 'Frohes neues Jahr 2027!');
  assert.equal(midnightText(-8000, 2027), '');
});

test('one more light every day of Advent', () => {
  assert.equal(lightsOn(new Date(2026, 11, 1)), 1);
  assert.equal(lightsOn(new Date(2026, 11, 24)), 24);
});

test('fireworks calm down after ten minutes', () => {
  assert.ok(rocketPause(1000, 1) < 2);
  assert.ok(rocketPause(601_000, 0) >= 15);
});

test('found eggs count for one year', () => {
  const stored = JSON.stringify({ year: 2027, found: ['now', 'start', 'quatsch'] });
  assert.deepEqual(foundEggs(stored, 2027), ['start', 'now']);
  assert.deepEqual(foundEggs(stored, 2028), []);
  assert.deepEqual(foundEggs('kaputt', 2027), []);
  assert.deepEqual(foundEggs(null, 2027), []);
});

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mediaUrl, defaultAudio, isJellyfin, baseVideo, itemMeta, groupItems } from '../js/jellyfin.js';

const codecs = { v: ['vp09', 'avc1'], a: ['opus', 'mp4a'] };
const ID = 'jf-0123456789abcdef0123456789abcdef';

test('YouTube videos keep their DASH manifest', () => {
  assert.equal(mediaUrl('jNQXAC9IVRw', { token: 'a.b', codecs }), 'media/jNQXAC9IVRw/manifest.mpd?t=a.b&v=vp09%2Cavc1&a=opus%2Cmp4a');
});

test('Jellyfin videos play HLS, with the track only when one was picked', () => {
  assert.equal(mediaUrl(`${ID}-a1`, { token: 't', codecs }), `media/${ID}-a1/master.m3u8?t=t&v=vp09%2Cavc1&a=opus%2Cmp4a`);
  assert.equal(mediaUrl(ID, { token: 't', codecs, track: 2 }), `media/${ID}/master.m3u8?t=t&v=vp09%2Cavc1&a=opus%2Cmp4a&track=2`);
});

test('German audio first, then the default track, then the first', () => {
  const t = (index, lang, isDefault = false) => ({ index, lang, name: '', default: isDefault });
  assert.equal(defaultAudio([t(1, 'eng', true), t(2, 'ger')]), 2);
  assert.equal(defaultAudio([t(1, 'eng'), t(2, 'fra', true)]), 2);
  assert.equal(defaultAudio([t(4, 'eng'), t(5, 'fra')]), 4);
  assert.equal(defaultAudio([]), null);
});

test('Jellyfin ids and their form without a track', () => {
  assert.ok(isJellyfin(ID) && isJellyfin(`${ID}-a12`));
  assert.ok(!isJellyfin('jNQXAC9IVRw') && !isJellyfin('jf-Ab12cdEF') && !isJellyfin(`${ID}-a`));
  assert.equal(baseVideo(`${ID}-a3`), ID);
  assert.equal(baseVideo(ID), ID);
  assert.equal(baseVideo('jNQXAC9IVRw'), 'jNQXAC9IVRw');
});

test('item lines show year and length', () => {
  assert.equal(itemMeta({ kind: 'movie', year: 2020, duration: 7200 }), '2020 · 2:00:00');
  assert.equal(itemMeta({ kind: 'series', year: 2021, duration: null }), 'Serie · 2021');
  assert.equal(itemMeta({ kind: 'season' }), 'Staffel');
  assert.equal(itemMeta({ kind: 'folder' }), 'Ordner');
});

test('search results come in groups: series, movies, videos, episodes', () => {
  const items = [
    { id: 'e1', kind: 'episode' }, { id: 'm1', kind: 'movie' }, { id: 's1', kind: 'series' },
    { id: 'e2', kind: 'episode' }, { id: 'v1', kind: 'video' }, { id: 'f1', kind: 'folder' },
  ];
  const groups = groupItems(items).map((g) => [g.label, g.items.map((i) => i.id)]);
  assert.deepEqual(groups, [
    ['Serien', ['s1']], ['Filme', ['m1']], ['Videos', ['v1']], ['Folgen', ['e1', 'e2']], ['Ordner', ['f1']],
  ]);
  assert.deepEqual(groupItems([{ id: 'm1', kind: 'movie' }]).map((g) => g.label), ['Filme']);
  assert.deepEqual(groupItems([]), []);
});

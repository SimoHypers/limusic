// node --test .github/scripts/*.test.cjs
const test = require('node:test');
const assert = require('node:assert');
const { similar } = require('./duplicates.cjs');

const form = (what, os) => `### What went wrong?\n\n${what}\n\n### Which system?\n\n${os}\n\n### Which version of Limusic?\n\n2.0.1`;
const pool = [
  { number: 1, title: 'Chromecast speaker support', body: 'Cast music to speakers.' },
  { number: 2, title: 'Lyrics are out of sync', body: form('The lines come too early.', 'Windows') },
  { number: 3, title: 'Window opens on the wrong screen', body: form('It opens on the left screen.', 'Windows') },
  { number: 4, title: 'Queue is empty after a restart', body: form('I closed the app and the queue was gone.', 'Linux') },
];

test('finds the same ask in other words, and never the report itself', () => {
  const item = { number: 9, title: '[Feature Request] Support Chromecast speakers', body: 'I would like to cast to my speakers.' };
  assert.deepEqual(similar(item, [...pool, item]).map(r => r.item.number), [1]);
});

test('the same system and version is not a match', () => {
  const item = { number: 9, title: 'Tray icon is missing', body: form('No icon next to the clock.', 'Windows') };
  assert.deepEqual(similar(item, pool), []);
});

test('an empty report matches nothing', () => {
  assert.deepEqual(similar({ number: 9, title: 'Bug', body: null }, pool), []);
});

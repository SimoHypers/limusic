// Finds earlier issues and ideas that look like a new one. Plain word overlap (tf-idf and cosine),
// no AI service: free, no key, and nothing in a report can talk it into anything.
// The threshold was picked by replaying December 2026: 101 new reports and ideas, 13 comments, 2 of them off.

const LIMIT = 3;
const THRESHOLD = 0.465;

const STOP = new Set(('a an and are as at be but by can do does for from get has have i if in into is it its me my no not of on or our so '
  + 'that the their them then there they this to too up was we were when where which while will with would you your '
  + 'limusic app please add feature request bug issue like just also only some more want use using make now would should could '
  + 'linux windows macos version system details went wrong anything else response').split(/\s+/));

// The version, system and "anything else" answers of the form say nothing about what the bug is.
const words = text => (text || '')
  .replace(/### (Which system\?|Which version of Limusic\?|System details)[\s\S]*?(?=\n### |$)/g, ' ')
  .replace(/```[\s\S]*?(```|$)|<!--[\s\S]*?-->|<[^>]+>|https?:\/\/\S+/g, ' ')
  .toLowerCase().normalize('NFKD').replace(/\p{M}/gu, '')
  .split(/[^\p{L}\p{N}]+/u)
  .map(w => w.replace(/(?<=\w{3})(ings?|ed|es|s)$/, ''))
  .filter(w => w.length > 1 && !STOP.has(w) && !/^\d+$/.test(w));

// A title says what a report is about, so its words count for far more than the text under it.
const counts = item => {
  const n = new Map();
  for (const w of words(item.body).slice(0, 60)) n.set(w, (n.get(w) || 0) + 1);
  for (const [w, k] of n) n.set(w, 1 + Math.log(k));
  for (const w of new Set(words(item.title))) n.set(w, (n.get(w) || 0) + 5);
  return n;
};

/** The items of `pool` most like `item`, best first: `[{ item, score }]`. */
function similar(item, pool, { limit = LIMIT, threshold = THRESHOLD } = {}) {
  const others = pool.filter(p => p.number !== item.number);
  const docs = [item, ...others].map(counts);
  const seenIn = new Map();
  for (const d of docs) for (const w of d.keys()) seenIn.set(w, (seenIn.get(w) || 0) + 1);
  const vectors = docs.map(d => {
    const v = new Map([...d].map(([w, n]) => [w, n * Math.log(docs.length / seenIn.get(w))]));
    return { v, size: Math.hypot(...v.values()) || 1 };
  });
  const [mine, ...rest] = vectors;
  return rest
    .map(({ v, size }, i) => {
      let dot = 0;
      for (const [w, x] of mine.v) dot += x * (v.get(w) || 0);
      return { item: others[i], score: dot / (mine.size * size) };
    })
    .filter(r => r.score >= threshold)
    .sort((a, b) => b.score - a.score)
    .slice(0, limit);
}

module.exports = { similar };

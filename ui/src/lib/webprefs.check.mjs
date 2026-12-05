// Self-check for the webview preference list (`webprefs.ts`), run by `pnpm test`:
//
//     node ui/src/lib/webprefs.check.mjs
//
// Prints "ok" and exits 0, or throws on the first broken invariant. The list is a copy of keys the
// app writes elsewhere, so the thing worth checking is that every one of them is still written
// there: a renamed key would otherwise drop out of every backup without a word. The list is read
// out of the source as text rather than imported, so this runs on a Node that cannot load a `.ts`.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const list = readFileSync(join(here, 'webprefs.ts'), 'utf8');
const array = list.slice(list.indexOf('WEB_PREF_KEYS = ['));
// Up to `] as const`: a comment in the list names `routes/playlist/[id]`, whose `]` ends it early.
const keys = [...array.slice(0, array.indexOf('] as const')).matchAll(/^\s*'([^']+)'/gm)].map((m) => m[1]);
if (keys.length < 16) throw new Error(`FAIL: read ${keys.length} keys out of the list`);
if (new Set(keys).size !== keys.length) throw new Error('FAIL: a preference is listed twice');

const own = new Set(['webprefs.ts', 'webprefs.check.mjs']);
function sources(dir) {
	const out = [];
	for (const name of readdirSync(dir)) {
		const path = join(dir, name);
		if (statSync(path).isDirectory()) out.push(...sources(path));
		else if (/\.(ts|svelte)$/.test(name) && !own.has(name)) out.push(path);
	}
	return out;
}
const files = sources(join(here, '..')).map((path) => readFileSync(path, 'utf8'));

for (const key of keys) {
	const quoted = [`'${key}'`, `"${key}"`, `\`${key}\``];
	if (!files.some((text) => quoted.some((q) => text.includes(q)))) {
		throw new Error(`FAIL: nothing writes ${key}, so a backup would never carry it`);
	}
}

console.log('ok');

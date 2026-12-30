// Export HugeIcons as SVG files for the app: outline, stroke 2 (but `weight`), no fill.
//   cd native && pnpm install && node icons.mjs PlayIcon PauseIcon ...
// Writes native/assets/icons/<Name>.svg. Add a name here, commit the file it writes.
// `<Name>:fill` writes `<Name>Fill.svg`, filled as well as stroked: the web UI's `fill-current`
// on a lit icon (a liked heart). `<Name>:flip` writes `<Name>Flip.svg`, turned half a turn (the
// web's `rotate-180`: CopyIcon so turned is the window's restore glyph).
import { createRequire } from 'node:module';
import { writeFileSync } from 'node:fs';

const icons = createRequire(import.meta.url)('@hugeicons/core-free-icons');

// Units an icon moves right: a triangle centered by its edges looks left of center in a round button.
const nudge = { PlayIcon: 1.2 };

// Drawn small and solid, so with thinner lines than the rest: the note on a friend's face.
const weight = { 'Music02Icon:fill': 1.25 };

const kebab = (s) => s.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
for (const arg of process.argv.slice(2)) {
	const [name, mode] = arg.split(':');
	const fill = mode === 'fill';
	const flip = mode === 'flip';
	const icon = icons[name];
	if (!icon) throw new Error(`no HugeIcon named ${name}`);
	const body = icon
		.map(([tag, attrs]) => {
			const a = Object.entries(attrs)
				.filter(([k]) => k !== 'key')
				.map(([k, v]) => `${kebab(k)}="${k === 'strokeWidth' ? (weight[arg] ?? 2) : v}"`)
				.join(' ');
			return `<${tag} ${a}/>`;
		})
		.join('');
	const drawn = flip ? `<g transform="rotate(180 12 12)">${body}</g>` : body;
	const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="${-(nudge[name] ?? 0)} 0 24 24" fill="${fill ? 'currentColor' : 'none'}">${drawn}</svg>\n`;
	const file = fill ? `${name}Fill` : flip ? `${name}Flip` : name;
	writeFileSync(new URL(`./assets/icons/${file}.svg`, import.meta.url), svg);
}

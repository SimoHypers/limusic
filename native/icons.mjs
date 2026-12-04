// Export HugeIcons as SVG files for the native app, drawn the way the web UI draws them: outline,
// stroke 2 (layout.css), no fill. Run from `ui/` so the package resolves:
//   cd ui && node ../native/icons.mjs PlayIcon PauseIcon ...
// Writes native/assets/icons/<Name>.svg. Add a name here, commit the file it writes.
// `<Name>:fill` writes `<Name>Fill.svg`, filled as well as stroked: the web UI's `fill-current`
// on a lit icon (a liked heart). `<Name>:flip` writes `<Name>Flip.svg`, turned half a turn (the
// web's `rotate-180`: CopyIcon so turned is the window's restore glyph).
import { createRequire } from 'node:module';
import { writeFileSync } from 'node:fs';

// Resolved from the working directory (ui/), not from this file.
const icons = createRequire(process.cwd() + '/')('@hugeicons/core-free-icons');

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
				.map(([k, v]) => `${kebab(k)}="${k === 'strokeWidth' ? 2 : v}"`)
				.join(' ');
			return `<${tag} ${a}/>`;
		})
		.join('');
	const drawn = flip ? `<g transform="rotate(180 12 12)">${body}</g>` : body;
	const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="${fill ? 'currentColor' : 'none'}">${drawn}</svg>\n`;
	const file = fill ? `${name}Fill` : flip ? `${name}Flip` : name;
	writeFileSync(new URL(`./assets/icons/${file}.svg`, import.meta.url), svg);
}

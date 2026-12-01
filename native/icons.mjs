// Export HugeIcons as SVG files for the native app, drawn the way the web UI draws them: outline,
// stroke 2 (layout.css), no fill. Run from `ui/` so the package resolves:
//   cd ui && node ../native/icons.mjs PlayIcon PauseIcon ...
// Writes native/assets/icons/<Name>.svg. Add a name here, commit the file it writes.
import { createRequire } from 'node:module';
import { writeFileSync } from 'node:fs';

// Resolved from the working directory (ui/), not from this file.
const icons = createRequire(process.cwd() + '/')('@hugeicons/core-free-icons');

const kebab = (s) => s.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
for (const name of process.argv.slice(2)) {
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
	const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none">${body}</svg>\n`;
	writeFileSync(new URL(`./assets/icons/${name}.svg`, import.meta.url), svg);
}

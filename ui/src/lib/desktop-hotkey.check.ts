// Self-check for `desktop-hotkey.ts`. node 22 runs TypeScript directly:
//
//     node --experimental-strip-types ui/src/lib/desktop-hotkey.check.ts
//
// Prints "ok" and exits 0, or throws on the first broken invariant.
import { desktopBinding } from './desktop-hotkey.ts';

const eq = (a: string, b: string, msg: string) => {
	if (a !== b) throw new Error(`${msg}: ${a} !== ${b}`);
};

const p = '/opt/limusic.AppImage';
eq(desktopBinding(p, false, 'play_pause', 'Ctrl+Alt+Space'), `${p} --hotkey play_pause`, 'plain');
eq(desktopBinding(p, true, 'mute', undefined), `${p} --hotkey mute`, 'unbound on Hyprland');
eq(
	desktopBinding(p, true, 'toggle_playlist', 'Alt+Shift+K'),
	`hl.bind("ALT + SHIFT + K", hl.dsp.exec_cmd("${p} --hotkey toggle_playlist"))`,
	'letter'
);
eq(
	desktopBinding(p, true, 'next_track', 'Ctrl+Alt+Right'),
	`hl.bind("CTRL + ALT + Right", hl.dsp.exec_cmd("${p} --hotkey next_track"))`,
	'arrow from the Rust defaults'
);
eq(
	desktopBinding(p, true, 'x', 'Super+ArrowUp'),
	`hl.bind("SUPER + Up", hl.dsp.exec_cmd("${p} --hotkey x"))`,
	'arrow from a recorded key'
);
eq(
	desktopBinding(p, true, 'x', 'Ctrl+-'),
	`hl.bind("CTRL + minus", hl.dsp.exec_cmd("${p} --hotkey x"))`,
	'punctuation'
);
eq(
	desktopBinding(p, true, 'x', 'Ctrl+Numpad5'),
	`hl.bind("CTRL + KP_5", hl.dsp.exec_cmd("${p} --hotkey x"))`,
	'numpad'
);
console.log('ok');

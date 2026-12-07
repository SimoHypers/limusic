// What Settings copies for a shortcut on Wayland, where the X11 grab only fires while a Limusic
// window has focus and the desktop binds the key instead (see `action_from_args` in hotkeys.rs).

// Our key tokens (`canonicalKeyFromCode`, plus the arrow names the Rust defaults use) to the xkb
// keysym names Hyprland binds by. Letters, digits, F-keys, Home, End, Insert, Delete, Tab and
// Escape are already the same.
const HYPR_KEYS: Record<string, string> = {
	ArrowUp: 'Up',
	ArrowDown: 'Down',
	ArrowLeft: 'Left',
	ArrowRight: 'Right',
	PageUp: 'Prior',
	PageDown: 'Next',
	Space: 'space',
	Enter: 'Return',
	Backspace: 'BackSpace',
	'-': 'minus',
	'=': 'equal',
	'[': 'bracketleft',
	']': 'bracketright',
	'\\': 'backslash',
	';': 'semicolon',
	"'": 'apostrophe',
	',': 'comma',
	'.': 'period',
	'/': 'slash'
};

function hyprKey(token: string): string {
	if (['Ctrl', 'Alt', 'Shift', 'Super'].includes(token)) return token.toUpperCase();
	const numpad = /^Numpad(\d)$/.exec(token);
	return numpad ? `KP_${numpad[1]}` : (HYPR_KEYS[token] ?? token);
}

/**
 * The command that runs `action` in the running instance. On Hyprland, which has no keyboard
 * settings page, the hyprland.lua line binding it to the shortcut's own keys instead.
 */
export function desktopBinding(
	program: string,
	hyprland: boolean,
	action: string,
	combo?: string
): string {
	const command = `${program} --hotkey ${action}`;
	if (!hyprland || !combo) return command;
	// A trailing '+' token can't occur: no key token is '+' itself.
	const keys = combo.split('+').map(hyprKey).join(' + ');
	return `hl.bind("${keys}", hl.dsp.exec_cmd("${command}"))`;
}

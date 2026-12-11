// The option list behind the player bar's "This computer" arrow. Pure so `audio-devices.check.ts`
// can verify the order, the deduplication and the default's name under plain Node.

/** mpv's name for "whatever the OS is using". Also the value a picker row with no device saves. */
export const SYSTEM_DEFAULT = 'auto';

export interface AudioDevice {
	name: string;
	/** The label the OS gives it ("MacBook Pro Speakers"). Not unique: two identical DACs share one. */
	description: string;
}

export interface AudioDeviceState {
	devices: AudioDevice[];
	/** The output the player is on right now — `auto` when it is the system default. */
	active: string;
	/** The saved choice, whether or not the OS is offering it at this moment. */
	preferred: string;
	/** The mpv name of the device the OS would route to, `''` when the platform will not say. */
	default: string;
}

export interface AudioDeviceOption {
	value: string;
	label: string;
}

/**
 * The picker's options: the system default first — naming the device it resolves to, because
 * "default" is the one row whose answer depends on the OS — then every output mpv lists, once each.
 *
 * mpv enumerates one physical device once per backend: macOS answers `coreaudio/UID` and
 * `avfoundation/UID` for the same speakers, which read as two identical rows. Devices are keyed by
 * what follows the backend (`UID`), so the first backend mpv listed wins and the twin is dropped.
 * A backend mpv lists under the name `auto` is dropped too: the first row already says that.
 *
 * A device mpv cannot name is dropped as well (no description, or the `Unknown` it gives a headset
 * that went away): `audio-devices` in `crates/player` does not list one, so this only holds a caller
 * to the same rule, and a row never reads `Unknown` or a bare UID.
 */
export function deviceOptions(
	devices: readonly AudioDevice[],
	systemDefault: string,
	defaultDevice = ''
): AudioDeviceOption[] {
	const unique: AudioDevice[] = [];
	const seen = new Set<string>();
	for (const d of devices) {
		if (!d.name || d.name === SYSTEM_DEFAULT) continue;
		if (!d.description || d.description.toLowerCase() === 'unknown') continue;
		const key = identity(d.name);
		if (seen.has(key)) continue;
		seen.add(key);
		unique.push(d);
	}

	const fallback = defaultDevice
		? unique.find((d) => identity(d.name) === identity(defaultDevice))
		: undefined;
	const label = fallback?.description ? `${systemDefault} (${fallback.description})` : systemDefault;

	const counts = new Map<string, number>();
	for (const d of unique) counts.set(d.description, (counts.get(d.description) ?? 0) + 1);

	const options: AudioDeviceOption[] = [{ value: SYSTEM_DEFAULT, label }];
	for (const d of unique) {
		const tag = (counts.get(d.description) ?? 0) > 1 ? ` (${tail(d.name)})` : '';
		options.push({ value: d.name, label: `${d.description}${tag}` });
	}
	return options;
}

/** What tells two entries of one physical device apart: everything after the backend. */
function identity(name: string): string {
	return (name.split('/').slice(1).join('/') || name).toLowerCase();
}

/** The last segment of mpv's device name, cut short: `coreaudio/UID` reads better as `UID`. */
function tail(name: string): string {
	const last = name.split('/').at(-1) ?? name;
	return last.length > 32 ? `${last.slice(0, 31)}…` : last;
}

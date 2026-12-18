// Self-check for the audio output picker's helpers in `audio-devices.ts`. Same shape as
// `timecode.check.ts`:
//
//     node --experimental-strip-types ui/src/lib/audio-devices.check.ts
//
// Prints "ok" and exits 0, or throws on the first broken invariant. Not imported by the app.
import { SYSTEM_DEFAULT, deviceOptions, type AudioDevice } from './audio-devices.ts';

function ok(cond: boolean, what: string): void {
	if (!cond) throw new Error(`FAIL: ${what}`);
}

// Measured with `mpv --audio-device=help` on a Mac: one physical device per backend, so the headset
// and the built-in speakers each appear twice.
const speakers: AudioDevice = { name: 'coreaudio/BuiltInSpeakerDevice', description: 'MacBook Pro Speakers' };
const speakersAvf: AudioDevice = { name: 'avfoundation/BuiltInSpeakerDevice', description: 'MacBook Pro Speakers' };
const headset: AudioDevice = { name: 'coreaudio/40-72-18-58-02-03:output', description: 'JBL Tune 770NC' };
const headsetAvf: AudioDevice = { name: 'avfoundation/40-72-18-58-02-03:output', description: 'JBL Tune 770NC' };

// One row per device, and the system default leads: it is the choice that survives every unplug.
{
	const options = deviceOptions([speakers, speakersAvf, headset, headsetAvf], 'System default');
	ok(options.length === 3, `four entries from two devices make three rows, got ${options.length}`);
	ok(options[0].value === SYSTEM_DEFAULT && options[0].label === 'System default', 'system default leads');
	ok(options[1].value === speakers.name, 'the first backend mpv listed wins');
	ok(options[1].label === 'MacBook Pro Speakers', 'a surviving device keeps its plain label');
	ok(options[2].value === headset.name && options[2].label === 'JBL Tune 770NC', 'the second device follows');
	ok(
		options.every((o) => !o.value.startsWith('avfoundation/')),
		'no avfoundation twin is offered'
	);
}

// "Default" is the one row whose answer depends on the OS, so it names the device it resolves to.
{
	const named = deviceOptions([speakers, speakersAvf, headset, headsetAvf], 'System default', headset.name);
	ok(named[0].label === 'System default (JBL Tune 770NC)', 'the default names its device');

	const other = deviceOptions([speakers, speakersAvf], 'System default', headset.name);
	ok(other[0].label === 'System default', 'a default mpv does not list stays unnamed');

	const silent = deviceOptions([speakers], 'System default', '');
	ok(silent[0].label === 'System default', 'no answer from the platform stays unnamed');
}

// A backend mpv lists under the name `auto` is dropped: the first row already says that.
{
	const withAuto = deviceOptions(
		[{ name: 'auto', description: 'Autoselect device' }, speakers],
		'System default'
	);
	ok(withAuto.length === 2, 'a listed auto is dropped');
	ok(withAuto[1].value === speakers.name, 'the real device still follows');
}

// Two identical DACs are two devices with one description, and both stay, told apart by their name.
{
	const a: AudioDevice = { name: 'coreaudio/USB-DAC-A', description: 'USB Audio DAC' };
	const b: AudioDevice = { name: 'coreaudio/USB-DAC-B', description: 'USB Audio DAC' };
	const dup = deviceOptions([a, b], 'System default');
	ok(dup.length === 3, 'both DACs are offered');
	ok(dup[1].label === 'USB Audio DAC (USB-DAC-A)', 'a colliding description takes the tail');
	ok(dup[2].label === 'USB Audio DAC (USB-DAC-B)', 'the second one too');
}

// What mpv cannot name is not offered: a nameless entry, and the `Unknown` description it gives a
// paired headset that went away. Rust drops both before the payload is built; this holds a caller
// to the same rule, so no row ever reads `Unknown` or a bare UID.
{
	const ghost = deviceOptions(
		[
			{ name: 'coreaudio/40-72-18-58-02-03:output', description: 'Unknown' },
			{ name: 'coreaudio/Bare', description: '' },
			{ name: '', description: 'Ghost' },
			speakers
		],
		'System default',
		'coreaudio/40-72-18-58-02-03:output'
	);
	ok(ghost.length === 2, 'only the named device follows the default');
	ok(ghost[0].label === 'System default', 'a default mpv cannot name stays unnamed');
	ok(ghost[1].label === 'MacBook Pro Speakers', 'the named device is offered');
}

// The Windows and Linux spellings go through the same rule: the backend is the part before the
// first slash, and the device is what follows it.
{
	const wasapi: AudioDevice = { name: 'wasapi/{0.0.0.00000000}.{abc}', description: 'Speakers (Realtek)' };
	const pulse: AudioDevice = { name: 'pulse/alsa_output.usb-headset', description: 'USB Headset' };
	const both = deviceOptions([wasapi, pulse], 'System default', `WASAPI/${'{0.0.0.00000000}.{abc}'}`);
	ok(both.length === 3, 'both platforms list one row each');
	ok(both[0].label === 'System default (Speakers (Realtek))', 'the default matches regardless of case');
	ok(both[2].label === 'USB Headset', 'a pulse sink keeps its description');
}

console.log('ok');

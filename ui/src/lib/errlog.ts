// Webview errors into `limusic.log`, so the diagnostics blob a user hands over covers the half of
// the app that runs in JavaScript. Before this, a blank screen or a rejected `invoke` left nothing
// in the log at all and the report was a screenshot of nothing happening.
import { invoke } from '@tauri-apps/api/core';

let last = '';
let lastAt = 0;

/** Send one line to the Rust log. Never throws: logging a failure must not cause one. */
export function logUi(level: 'info' | 'warn' | 'error', message: string) {
	const now = Date.now();
	// An error thrown inside an `$effect` re-fires every frame; the log file has no size cap.
	if (message === last && now - lastAt < 5000) return;
	last = message;
	lastAt = now;
	invoke('log_ui', { level, message }).catch(() => {});
}

/** Install the global handlers. Call once per window, as early as possible. */
export function initErrorLog() {
	// The engine string is the first thing asked about on a rendering bug, and WebKitGTK's release
	// is not in it, so it goes in the log where the report picks it up for free.
	logUi('info', `webview ${navigator.userAgent}`);
	window.addEventListener('error', (e) =>
		logUi('error', `${e.message} (${e.filename}:${e.lineno}:${e.colno})`)
	);
	window.addEventListener('unhandledrejection', (e) =>
		logUi('error', `unhandled rejection: ${describe(e.reason)}`)
	);
	setInterval(logHealth, HEALTH_EVERY);
	setInterval(probeFrame, PROBE_EVERY);
}

// A window that froze after hours (#807) left nothing in the log to say what the page was doing.
// These two lines are the page's half of `webhealth.rs`: how big it had grown, and whether frames
// still reach the screen while JavaScript runs. Log only: neither ever reloads anything.
const HEALTH_EVERY = 15 * 60_000;
const PROBE_EVERY = 15_000;
const NO_FRAME = 5_000;

/** `ui health route=/<first segment> dom=.. anims=.. imgs=..`. Deeper segments carry ids. */
function logHealth() {
	const route = location.pathname.split('/').filter(Boolean)[0] ?? '';
	const dom = document.getElementsByTagName('*').length;
	const anims = document.getAnimations?.().length ?? 0;
	logUi('info', `ui health route=/${route} dom=${dom} anims=${anims} imgs=${document.images.length}`);
}

// When the probe's frame was asked for, while it has not come.
let frameAsked: number | null = null;
let frameLate = false;

/**
 * One `requestAnimationFrame` every 15 s, never a loop (docs/UI-PERFORMANCE.md), and only in a
 * visible, focused window: an occluded or unfocused one is allowed to get no frames at all. A frame
 * still missing 5 s later is a page whose timers run while nothing reaches the screen.
 */
function probeFrame() {
	if (frameAsked !== null) return; // still owed: the stall is already being timed
	if (document.visibilityState !== 'visible' || !document.hasFocus()) return;
	const asked = performance.now();
	frameAsked = asked;
	frameLate = false;
	const timer = setTimeout(() => {
		// Focus may have moved away meanwhile, which explains a missing frame by itself.
		if (frameAsked !== asked || document.visibilityState !== 'visible' || !document.hasFocus()) {
			return;
		}
		frameLate = true;
		logUi('warn', 'ui: no frame for 5s while focused (timers alive)');
	}, NO_FRAME);
	requestAnimationFrame(() => {
		clearTimeout(timer);
		if (frameLate) {
			const secs = Math.round((performance.now() - asked) / 1000);
			logUi('info', `ui: frame came after ${secs}s`);
		}
		frameAsked = null;
		frameLate = false;
	});
}

function describe(reason: unknown): string {
	if (reason instanceof Error) return `${reason.message}\n${reason.stack ?? ''}`;
	return String(reason);
}

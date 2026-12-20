// Spotify Canvas (canvas.rs). One owner for the connection, because two places read it: Appearance
// settings, which connects and disconnects, and the now-playing view, which only asks for a canvas
// while connected. The cookie itself never comes back from Rust; this only knows whether one is kept.
import { convertFileSrc } from '@tauri-apps/api/core';
import * as api from '$lib/api';

export const canvasLink = $state({ connected: false });

let asked = false;
/** Learn whether a cookie is kept. Any reader may call it; only the first asks. */
export function loadCanvasLink() {
	if (asked) return;
	asked = true;
	api.spotifyCanvasStatus()
		.then((on) => (canvasLink.connected = on))
		.catch(() => (asked = false));
}

/** Rejects with `bad_cookie` or `spotify_changed` (or a network error) and keeps nothing. */
export async function connectCanvasLink(cookie: string) {
	await api.spotifyCanvasConnect(cookie);
	known.clear();
	canvasLink.connected = true;
}

export async function disconnectCanvasLink() {
	await api.spotifyCanvasDisconnect();
	canvasLink.connected = false;
}

// What each song plays, once Rust has said, so reopening the player view (or coming back to a song)
// shows its canvas on the first frame instead of after a round trip. Rust keeps the lasting copy
// (SQLite and the video on disk); this is only the page's memory of it. A remote URL isn't kept:
// it means the file is still downloading, and the next ask gets the file. Only answers are kept:
// a failed ask (Rust's `not_showing` after a quick skip, or the network) is asked again next time.
const known = new Map<string, string | null>();
/** Bumped when the memory is emptied, so an ask already in flight doesn't fill it back in. */
let generation = 0;
const isRemote = (src: string) => /^https?:/.test(src);

/** What `videoId` plays, if the page already knows: a src, `null` for none, `undefined` for unknown. */
export const canvasKnown = (videoId: string) => known.get(videoId);

/** What `videoId` plays: a src for `<video>`, or `null` when it has no canvas. */
export async function canvasFor(videoId: string): Promise<string | null> {
	const hit = known.get(videoId);
	if (hit !== undefined) return hit;
	const asked = generation;
	const found = await api.spotifyCanvas(videoId);
	const src = found && !isRemote(found) ? convertFileSrc(found) : found;
	if (asked === generation && (!found || !isRemote(found))) {
		if (known.size > 1000) known.clear();
		known.set(videoId, src);
	}
	return src;
}

/** A src that failed to play (a cleared cache took the file): ask Rust again next time. */
export const forgetCanvas = (videoId: string) => known.delete(videoId);

/** "Clear caches" emptied Rust's copy: empty the page's too, asks in flight included. */
export function forgetAllCanvases() {
	known.clear();
	generation++;
}

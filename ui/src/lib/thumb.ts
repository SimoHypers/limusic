import { convertFileSrc } from '@tauri-apps/api/core';

// Rewrite a Google image URL to (about) the pixel size a slot actually renders, so WebKitGTK
// doesn't decode a 544px (or 1080p) image for a 40px row. Only lh3/yt3 googleusercontent-style
// URLs carry the size in the URL (`=w544-h544` / `=s576` suffixes). A video's i.ytimg thumb has its
// sizes as separate files that can 404, so only the big player swaps one (see below); anything else
// is returned unchanged.
export function thumb(url: string | undefined | null, px: number): string | undefined {
	if (!url) return undefined;
	// Local library artwork is a path on this machine, not a URL. The webview can't open a bare
	// path, so hand it through Tauri's asset protocol. Kept here rather than at the command
	// boundary so what gets stored (queue, Shortcuts) stays the real path — which is also what
	// MPRIS needs.
	if (url.startsWith('/') || /^[A-Za-z]:[\\/]/.test(url)) return convertFileSrc(url);
	// Every InnerTube reply, /player included, tops a video's thumbs out at 426x240, which the big
	// player crops square and stretches (#425). Ask for the 1280x720 file instead; not every video
	// has one, so the caller steps down to the original on a miss (`isMissingThumb`).
	const video = /^https:\/\/i\.ytimg\.com\/vi\/([\w-]{11})\//.exec(url);
	if (video && px >= 720) return `https://i.ytimg.com/vi/${video[1]}/maxresdefault.jpg`;
	if (/=w\d+-h\d+/.test(url)) return url.replace(/=w\d+-h\d+/, `=w${px}-h${px}`);
	if (/=s\d+/.test(url)) return url.replace(/=s\d+/, `=s${px}`);
	return url;
}

// A cover for a track whose own art did not load: YouTube's picture for the video itself, which is
// on a host nothing else in the app asks for. A music track's picture is its square art letterboxed
// in a 16:9 frame, so a square box's `object-cover` crops straight back to the art. Checked against
// the art itself on two tracks: `mqdefault` and `maxresdefault` crop to it pixel for pixel (1.00),
// while `hqdefault` and `sddefault` are a different picture (0.2), so those two are never asked
// for. `maxresdefault` is 1280x720 and 404s for a lot of tracks, where YouTube answers with a
// 120x90 grey frame that `isMissingThumb` reads as the miss, so it is only worth a big slot.
// `undefined` for anything that is not a video id, which leaves a local file its logo.
export const frameCover = (videoId: string | undefined | null, px: number): string | undefined =>
	/^[\w-]{11}$/.test(videoId ?? '')
		? `https://i.ytimg.com/vi/${videoId}/${px >= 480 ? 'maxresdefault' : 'mqdefault'}.jpg`
		: undefined;

// i.ytimg answers a size it doesn't have with a 404 *and* a 120x90 grey picture, which a webview
// may load without firing `error`. Read that picture as the miss it is.
export function isMissingThumb(e: Event): boolean {
	const img = e.currentTarget as HTMLImageElement;
	return img.naturalWidth === 120 && img.naturalHeight === 90;
}

/** The covers one slot tries for a track, in order: the art the track came with, then the video's
 *  own picture (its big file, then the one every video has). Index it with the slot's failure
 *  count; past the end is the logo. */
export const coverRungs = (
	url: string | undefined | null,
	videoId: string | undefined | null,
	px: number
): (string | undefined)[] => [
	thumb(url, px),
	frameCover(videoId, px),
	px >= 480 ? frameCover(videoId, 120) : undefined
];

/** The rung a slot moves to after a cover failed. `skipRetry` is for the one case where step 1 is
 *  the URL that just failed: when the sized URL is the original (a local file, or a CDN URL with no
 *  size suffix), retrying it would only fetch the same dead URL again. */
export const nextRung = (step: number, skipRetry = false): number =>
	step === 0 && skipRetry ? 2 : step + 1;

// Self-check for the URL rewrites in `thumb.ts`. Plain node, like the other checks here:
//
//     node --experimental-strip-types ui/src/lib/thumb.check.ts
//
// Prints "ok" and exits 0, or throws on the first broken invariant. Not imported by the app.
import { coverRungs, frameCover, nextRung, thumb } from './thumb.ts';

function ok(cond: boolean, what: string): void {
	if (!cond) throw new Error(`FAIL: ${what}`);
}

// The shape WEB_REMIX hands out for a video, /player included: 400x225 or 426x240, and the `sqp`
// crop is signed, so it can't be asked for bigger.
const video =
	'https://i.ytimg.com/vi/PtHEr7siapo/sddefault.jpg?sqp=-oaymwEWCJADEOEBIAQqCghqEJQEGHgg6AJIWg&rs=x';
ok(
	thumb(video, 720) === 'https://i.ytimg.com/vi/PtHEr7siapo/maxresdefault.jpg',
	'the big player asks for the 1280x720 video thumb (#425)'
);
ok(thumb(video, 400) === video, 'every smaller slot keeps the thumb YouTube sent');
ok(
	thumb('https://lh3.googleusercontent.com/x=w120-h120-l90-rj', 720) ===
		'https://lh3.googleusercontent.com/x=w720-h720-l90-rj',
	'album art is still resized in its URL'
);
ok(thumb('https://yt3.ggpht.com/y=s176', 400) === 'https://yt3.ggpht.com/y=s400', '=s art too');

// The fallback behind a cover that failed to load (#729): the video's own picture, which for a music
// track is the same art letterboxed. `mqdefault` for a row, `maxresdefault` for the big player.
ok(
	frameCover('sWcLccMuCA8', 120) === 'https://i.ytimg.com/vi/sWcLccMuCA8/mqdefault.jpg',
	'a failed cover falls back to the video picture'
);
ok(
	frameCover('sWcLccMuCA8', 720) ===
		'https://i.ytimg.com/vi/sWcLccMuCA8/maxresdefault.jpg',
	'a big slot asks for the 1280 picture'
);
ok(frameCover('/music/xtal.mp3', 96) === undefined, 'a local file has no picture to fall back to');
ok(frameCover(undefined, 96) === undefined, 'and neither has a row without an id');

// What a slot walks through, in order: its own art, the video picture, and on a big slot the small
// file too, since the 1280 one is the one that goes missing.
const art = 'https://yt3.googleusercontent.com/x=w120-h120-l90-rj';
ok(
	coverRungs(art, 'sWcLccMuCA8', 96).join() ===
		'https://yt3.googleusercontent.com/x=w96-h96-l90-rj,https://i.ytimg.com/vi/sWcLccMuCA8/mqdefault.jpg,',
	'a row falls back to the video picture and then to the logo'
);
ok(
	coverRungs(art, 'sWcLccMuCA8', 720).join() ===
		'https://yt3.googleusercontent.com/x=w720-h720-l90-rj,https://i.ytimg.com/vi/sWcLccMuCA8/maxresdefault.jpg,https://i.ytimg.com/vi/sWcLccMuCA8/mqdefault.jpg',
	'the big player tries 1280 and then the small file'
);

// How a slot steps between them. A card whose sized URL is the original has nothing to retry:
// fetching the same dead URL again is the request the ladder exists to save.
ok(nextRung(0, true) === 2, 'a card whose sized URL is the original skips the repeated retry');
ok(nextRung(0, false) === 1, 'a card retries its own art once when the sized URL differed');
ok(nextRung(1, true) === 2 && nextRung(2, false) === 3, 'and climbs one rung at a time after that');

console.log('ok');

// The Recap's share card: a 1080x1920 story image drawn on a canvas, saved or copied as a PNG.
// Drawn by hand, not captured from the slides: none of the three webviews can screenshot its own
// page, and a DOM-to-SVG copy taints the canvas on WebKit. Covers load with CORS (googleusercontent
// and ytimg allow it, see `artroom.svelte.ts`); anything else is never drawn, so the canvas can't
// taint and `toBlob` can't throw.
// Limusic's own look, the same for everyone whatever their theme: lime field, ink and red. The
// image leaves the app, and a card people recognise in a feed is the point of it.
import { NOTE, RIND } from './components/LogoMark.svelte';

export interface Card {
	/** "Recap 2026" */
	heading: string;
	/** Already formatted: "18,572" */
	minutes: string;
	minutesLabel: string;
	songLabel: string;
	song: { title: string; artist: string; cover?: string };
	artistsLabel: string;
	artists: string[];
	songsLabel: string;
	songs: string[];
	/** Bottom right, the listener type. */
	badge?: string;
}

const W = 1080;
const H = 1920;
const PAD = 88;
const LIME = '#B8F53A';
const INK = '#0D0B14';
const RED = '#F21B3F';
const CREAM = '#FFF6EA';
const DISPLAY = "'Montserrat Variable', ui-sans-serif, sans-serif";
const DIGITS = "'Oxanium Variable', 'Montserrat Variable', ui-sans-serif, sans-serif";

const load = (src: string) =>
	new Promise<HTMLImageElement | null>((done) => {
		const img = new Image();
		img.crossOrigin = 'anonymous';
		img.onload = () => done(img);
		img.onerror = () => done(null);
		img.src = src;
	});

function rounded(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
	ctx.beginPath();
	ctx.moveTo(x + r, y);
	ctx.arcTo(x + w, y, x + w, y + h, r);
	ctx.arcTo(x + w, y + h, x, y + h, r);
	ctx.arcTo(x, y + h, x, y, r);
	ctx.arcTo(x, y, x + w, y, r);
	ctx.closePath();
}

/** `text` cut to `max` px with an ellipsis, by code point so an emoji is never split. */
function fit(ctx: CanvasRenderingContext2D, text: string, max: number): string {
	if (ctx.measureText(text).width <= max) return text;
	const chars = Array.from(text);
	let [lo, hi] = [0, chars.length];
	while (lo < hi) {
		const mid = (lo + hi + 1) >> 1;
		if (ctx.measureText(chars.slice(0, mid).join('') + '…').width <= max) lo = mid;
		else hi = mid - 1;
	}
	return chars.slice(0, lo).join('').trimEnd() + '…';
}

function logo(ctx: CanvasRenderingContext2D, x: number, y: number, size: number, color: string) {
	ctx.save();
	ctx.translate(x, y);
	ctx.scale(size / 200, size / 200);
	ctx.fillStyle = color;
	ctx.fill(new Path2D(RIND));
	ctx.fill(new Path2D(NOTE));
	ctx.restore();
}

/** A field of dots that shrink away from (`cx`, `cy`), the slides' halftone. */
function halftone(ctx: CanvasRenderingContext2D, cx: number, cy: number, reach: number) {
	ctx.fillStyle = 'rgba(13,11,20,0.13)';
	for (let y = 14; y < H; y += 30) {
		for (let x = 14; x < W; x += 30) {
			const r = 5.5 * (1 - Math.hypot(x - cx, y - cy) / reach);
			if (r < 0.6) continue;
			ctx.beginPath();
			ctx.arc(x, y, r, 0, Math.PI * 2);
			ctx.fill();
		}
	}
}

/** A starburst sticker centred on (`x`, `y`). */
function sticker(ctx: CanvasRenderingContext2D, x: number, y: number, r: number, tilt: number, text: string, font: string) {
	ctx.save();
	ctx.translate(x, y);
	ctx.rotate(tilt);
	ctx.beginPath();
	const spikes = 14;
	for (let i = 0; i < spikes * 2; i++) {
		const a = (i / (spikes * 2)) * Math.PI * 2 - Math.PI / 2;
		const d = i % 2 ? r * 0.8 : r;
		ctx.lineTo(Math.cos(a) * d, Math.sin(a) * d);
	}
	ctx.closePath();
	ctx.fillStyle = RED;
	ctx.fill();
	ctx.fillStyle = CREAM;
	ctx.font = font;
	ctx.textAlign = 'center';
	ctx.textBaseline = 'middle';
	ctx.fillText(text, 0, 4);
	ctx.restore();
}

/** A pill of `text`, right-aligned at `right` or centred on `cx`, filled or outlined. */
function pill(
	ctx: CanvasRenderingContext2D,
	text: string,
	at: { right?: number; cx?: number },
	y: number,
	font: string,
	fill: string | null,
	ink: string
) {
	ctx.font = font;
	const w = ctx.measureText(text).width + 56;
	const h = 64;
	const x = at.right !== undefined ? at.right - w : (at.cx ?? 0) - w / 2;
	rounded(ctx, x, y - h / 2, w, h, h / 2);
	if (fill) {
		ctx.fillStyle = fill;
		ctx.fill();
	} else {
		ctx.lineWidth = 4;
		ctx.strokeStyle = ink;
		ctx.stroke();
	}
	ctx.fillStyle = ink;
	ctx.textAlign = 'center';
	ctx.textBaseline = 'middle';
	ctx.fillText(text, x + w / 2, y + 2);
}

/** The card as PNG bytes. */
export async function drawCard(d: Card): Promise<Uint8Array> {
	const canvas = document.createElement('canvas');
	canvas.width = W;
	canvas.height = H;
	const ctx = canvas.getContext('2d');
	if (!ctx) throw new Error('no canvas');
	const font = (weight: number, px: number, family = DISPLAY) => `${weight} ${px}px ${family}`;
	// A weight the page hasn't drawn yet is only fetched on demand, and the canvas won't wait.
	await Promise.all(
		[...[600, 700, 800, 900].map((w) => font(w, 40)), font(800, 40, DIGITS)].map((f) =>
			document.fonts.load(f).catch(() => null)
		)
	);
	const cover = d.song.cover?.startsWith('https:') ? await load(d.song.cover) : null;

	ctx.fillStyle = LIME;
	ctx.fillRect(0, 0, W, H);
	halftone(ctx, W, 0, 820);
	halftone(ctx, 0, H, 720);

	// Header: the mark and the name, the year's title in a pill.
	logo(ctx, PAD, 98, 76, INK);
	ctx.fillStyle = INK;
	ctx.font = font(900, 54);
	ctx.textAlign = 'left';
	ctx.textBaseline = 'alphabetic';
	ctx.fillText('Limusic', PAD + 92, 158);
	pill(ctx, d.heading.toLocaleUpperCase(), { right: W - PAD }, 138, font(800, 30), null, INK);

	// The song of the year as a polaroid taped to the card, tilted, with its #1 sticker.
	const [pw, pad, foot] = [600, 28, 92];
	const ph = pad + (pw - 2 * pad) + foot;
	const [px, py] = [(W - pw) / 2, 236];
	ctx.save();
	ctx.translate(px + pw / 2, py + ph / 2);
	ctx.rotate((-3 * Math.PI) / 180);
	ctx.translate(-pw / 2, -ph / 2);
	ctx.save();
	ctx.shadowColor = 'rgba(0,0,0,0.35)';
	ctx.shadowBlur = 60;
	ctx.shadowOffsetY = 24;
	ctx.fillStyle = '#ffffff';
	ctx.fillRect(0, 0, pw, ph);
	ctx.restore();
	const side = pw - 2 * pad;
	if (cover) {
		// Cropped to a square from the middle: a video thumbnail is 16:9.
		const s = Math.min(cover.naturalWidth, cover.naturalHeight);
		ctx.drawImage(cover, (cover.naturalWidth - s) / 2, (cover.naturalHeight - s) / 2, s, s, pad, pad, side, side);
	} else {
		ctx.fillStyle = INK;
		ctx.fillRect(pad, pad, side, side);
		logo(ctx, pad + side * 0.3, pad + side * 0.3, side * 0.4, LIME);
	}
	ctx.fillStyle = 'rgba(255,255,255,0.6)';
	ctx.save();
	ctx.translate(pw / 2, -6);
	ctx.rotate((-4 * Math.PI) / 180);
	ctx.fillRect(-90, -24, 180, 48);
	ctx.restore();
	ctx.restore();
	sticker(ctx, px + 24, py + 30, 96, (-12 * Math.PI) / 180, '#1', font(900, 78));

	ctx.textAlign = 'center';
	ctx.textBaseline = 'alphabetic';
	ctx.fillStyle = INK;
	ctx.font = font(800, 30);
	ctx.fillText(fit(ctx, d.songLabel.toLocaleUpperCase(), W - 2 * PAD), W / 2, 978);
	ctx.font = font(900, 72);
	ctx.fillText(fit(ctx, d.song.title, W - 2 * PAD), W / 2, 1058);
	ctx.fillStyle = 'rgba(13,11,20,0.72)';
	ctx.font = font(600, 40);
	ctx.fillText(fit(ctx, d.song.artist, W - 2 * PAD), W / 2, 1112);

	// Minutes, on an ink band.
	rounded(ctx, PAD, 1160, W - 2 * PAD, 236, 44);
	ctx.fillStyle = INK;
	ctx.fill();
	ctx.fillStyle = LIME;
	ctx.font = font(800, 150, DIGITS);
	ctx.fillText(fit(ctx, d.minutes, W - 2 * PAD - 80), W / 2, 1310);
	ctx.fillStyle = 'rgba(255,246,234,0.8)';
	ctx.font = font(700, 36);
	ctx.fillText(fit(ctx, d.minutesLabel, W - 2 * PAD - 80), W / 2, 1364);

	// Top artists and top songs, side by side.
	const colW = W / 2 - PAD - 30;
	const columns: [string, string[], number][] = [
		[d.artistsLabel, d.artists, PAD],
		[d.songsLabel, d.songs, W / 2 + 30]
	];
	ctx.textAlign = 'left';
	for (const [label, rows, x] of columns) {
		ctx.fillStyle = INK;
		ctx.font = font(900, 30);
		ctx.fillText(fit(ctx, label.toLocaleUpperCase(), colW), x, 1468);
		rows.slice(0, 5).forEach((row, i) => {
			const y = 1530 + i * 60;
			ctx.fillStyle = RED;
			ctx.font = font(900, 36);
			ctx.fillText(String(i + 1), x, y);
			ctx.fillStyle = INK;
			ctx.font = font(700, 36);
			ctx.fillText(fit(ctx, row, colW - 50), x + 50, y);
		});
	}

	// Footer.
	ctx.fillStyle = INK;
	ctx.font = font(900, 36);
	ctx.textAlign = 'left';
	ctx.fillText('limusic.app', PAD, H - 62);
	if (d.badge) pill(ctx, d.badge, { right: W - PAD }, H - 74, font(800, 30), RED, CREAM);

	const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, 'image/png'));
	if (!blob) throw new Error('no image');
	return new Uint8Array(await blob.arrayBuffer());
}

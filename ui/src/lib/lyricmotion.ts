// How a synced lyric moves, shared by the lyrics view and the line under the now-playing cover.
// The numbers are Better Lyrics' defaults (@braccato/core, MIT), which is the feel this aims at.
// Only the word being sung is rewritten per frame, and only its sweep. A held note's halo and crest
// are classes its letters take once (`.lyric-halo`, `.lyric-held` in layout.css).
import type { LyricWord } from './api';

type Timed = Pick<LyricWord, 'start_ms' | 'end_ms'>;

/** The soft edge of the sweep, in em: a short word and a long one light at the same softness. */
const FEATHER = 0.5;
/** A word not sung yet: the foreground a little over half way to the background, opaque (a
 *  translucent text colour brightens where glyphs overlap, #191). Not `--muted-foreground`: themes
 *  keep that close to the foreground so secondary text stays readable, which left the sweep at
 *  1.33:1 on Material dark and 1.00:1 on Neon light (#720). This is 2.7:1 to 4.8:1 on every theme,
 *  and the word stays at least 2.6:1 against the background. */
const DIM = 'color-mix(in oklab, var(--foreground) 55%, var(--background))';
const LIT = 'var(--foreground)';
const UNSUNG = `background-image:linear-gradient(${DIM},${DIM})`;
const SUNG = `background-image:linear-gradient(${LIT},${LIT})`;

/** How far the singer has got through a word, 0 to 1. */
export function progress(w: Timed, ms: number): number {
	const span = w.end_ms - w.start_ms;
	if (span <= 0) return ms >= w.start_ms ? 1 : 0;
	return Math.min(1, Math.max(0, (ms - w.start_ms) / span));
}

/** The word's inline style: lit up to the singer, a soft edge, dim after it. A word before or
 *  after its time gets the same string every frame, so only the one being sung is rewritten.
 *  No word rises as it is sung (Apple's lift, Better Lyrics' wobble): moving every word cost the
 *  lyrics tab 40% to 49% of a core on WebKitGTK 2.52 as a CSS transition and 46% to 57% written per
 *  frame, for a movement of two pixels. Held notes still crest (`letters`). */
export function sweep(w: Timed, ms: number): string {
	const p = progress(w, ms);
	if (p <= 0) return UNSUNG;
	if (p >= 1) return SUNG;
	// The lit stop runs from one feather before the word to its end, the dim stop from its start
	// to one feather after, so the edge is always FEATHER wide and nothing shows lit at p = 0.
	const at = (p * 100).toFixed(2);
	const lit = ((1 - p) * FEATHER).toFixed(3);
	const dim = (p * FEATHER).toFixed(3);
	return `background-image:linear-gradient(90deg,${LIT} calc(${at}% - ${lit}em),${DIM} calc(${at}% + ${dim}em))`;
}

/** A held note's letter glows from when it is reached until a moment after the whole note ends,
 *  so the glow builds across the note and lets go of it at once. */
export function glowing(letter: Timed, note: Timed, ms: number): boolean {
	return ms >= letter.start_ms && ms < note.end_ms + 150;
}

/** A held note: long enough that its letters can light and lift one by one. */
const HELD_MS = 1000;
const MAX_LETTERS = 12;
// Scripts whose letters stand alone. Splitting a joined script (Arabic, Devanagari, Thai...) into
// boxes would break its shaping, so those words light whole.
const SEPARABLE = /^[\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}\p{M}\p{N}\p{P}]+$/u;
const graphemes = new Intl.Segmenter(undefined, { granularity: 'grapheme' });

/** A held word's letters, each with its share of the word's time, or null for a word that lights
 *  whole. */
export function letters(w: LyricWord): LyricWord[] | null {
	const text = w.text.trimEnd();
	const span = w.end_ms - w.start_ms;
	if (span < HELD_MS || !SEPARABLE.test(text)) return null;
	const parts = Array.from(graphemes.segment(text), (s) => s.segment);
	if (parts.length < 2 || parts.length > MAX_LETTERS) return null;
	return parts.map((text, i) => ({
		text,
		start_ms: w.start_ms + (span * i) / parts.length,
		end_ms: w.start_ms + (span * (i + 1)) / parts.length
	}));
}

/** The lyrics' scroll easing: a slow start, a quick middle, a long settle. */
export const SCROLL_EASE = 'cubic-bezier(0.86, 0, 0.2, 1)';

/** How long a line `rel` lines from the one scrolled to takes to get there. The lines ahead of the
 *  motion arrive first, the ones trailing it later the further back they are, so the column moves
 *  with some give instead of as one block. */
export function scrollMs(rel: number, ahead: boolean): number {
	const n = Math.abs(rel);
	if (ahead && n > 0) return 750 + Math.min(n, 6) * 20;
	return 750 + Math.log(n + 2) * 80 + (n + 1) * 20;
}

export type LyricsAnim =
	| 'bounce'
	| 'float'
	| 'wave'
	| 'pop'
	| 'slide'
	| 'morph'
	| 'liquid'
	| 'elastic'
	| 'bloom'
	| 'cascade'
	| 'swing'
	| 'none';

export type LyricsStyle =
	| 'feather'
	| 'accent'
	| 'crisp'
	| 'word'
	| 'aurora'
	| 'shimmer'
	| 'spotlight'
	| 'morph';

export const LYRICS_ANIMS: LyricsAnim[] = [
	'bounce',
	'float',
	'wave',
	'pop',
	'slide',
	'morph',
	'liquid',
	'elastic',
	'bloom',
	'cascade',
	'swing',
	'none'
];

export const LYRICS_STYLES: LyricsStyle[] = [
	'feather',
	'accent',
	'crisp',
	'word',
	'aurora',
	'shimmer',
	'spotlight',
	'morph'
];

export interface EnhancedWordOpts {
	anim: LyricsAnim;
	style: LyricsStyle;
	strength: number;
	glow: number;
	reducedMotion?: boolean;
	index?: number;
	nextStartMs?: number;
}

interface WordMotion {
	transform: string;
	blurPx: number;
}

export const ENHANCED_FADE_MS = 280;

export function enhancedWordFading(word: Timed, ms: number): boolean {
	return ms >= word.end_ms && ms - word.end_ms < ENHANCED_FADE_MS;
}

function motionEndMs(word: Timed, opts: Pick<EnhancedWordOpts, 'anim' | 'nextStartMs'>): number {
	const dur = word.end_ms - word.start_ms;
	switch (opts.anim) {
		case 'slide':
			return word.start_ms + 280;
		case 'morph': {
			const d = clamp(dur, 200, 900);
			const nextStart = opts.nextStartMs;
			if (nextStart === undefined || nextStart - word.end_ms > 500) return word.start_ms + d;
			return word.start_ms + Math.max(d, nextStart - word.start_ms - 370) + 200;
		}
		case 'bloom':
			return word.start_ms + clamp(dur, 220, 800) + 260;
		case 'cascade':
			return word.start_ms + 460;
		case 'liquid':
			return word.start_ms + 560;
		case 'elastic':
			return word.start_ms + 640;
		case 'swing':
			return word.start_ms + 500;
		case 'bounce':
			return word.start_ms + 560;
		case 'float':
			return word.start_ms + Math.max(220, dur) + 260;
		case 'wave':
			return word.start_ms + 700;
		case 'pop':
			return word.start_ms + 320;
		default:
			return word.start_ms;
	}
}

export function enhancedWordStyled(
	word: Timed,
	ms: number,
	opts: Pick<EnhancedWordOpts, 'anim' | 'strength' | 'reducedMotion' | 'index' | 'nextStartMs'>
): boolean {
	if (ms < word.end_ms) return false;
	if (ms - word.end_ms < ENHANCED_FADE_MS) return true;
	if (opts.reducedMotion || opts.anim === 'none' || opts.strength <= 0) return false;
	return ms < motionEndMs(word, opts);
}

const ENHANCED_DIM = 'color-mix(in oklab, var(--muted-foreground) 45%, transparent)';
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const smoothstep = (u: number) => {
	const c = clamp(u, 0, 1);
	return c * c * (3 - 2 * c);
};

const fmtPx = (v: number) => (Math.abs(v) < 0.005 ? '0' : `${v.toFixed(2)}px`);

function formatTransform(
	x: number,
	y: number,
	scaleX = 1,
	scaleY = 1,
	rotDeg = 0,
	skewXDeg = 0
): string {
	const hasScale = Math.abs(scaleX - 1) > 0.001 || Math.abs(scaleY - 1) > 0.001;
	const hasRot = Math.abs(rotDeg) > 0.05;
	const hasSkew = Math.abs(skewXDeg) > 0.05;
	if (Math.abs(x) < 0.005 && Math.abs(y) < 0.005 && !hasScale && !hasRot && !hasSkew) {
		return 'translate3d(0,0,0)';
	}
	let out = `translate3d(${fmtPx(x)},${fmtPx(y)},0)`;
	if (hasScale) {
		out +=
			Math.abs(scaleX - scaleY) < 0.001
				? ` scale(${scaleX.toFixed(3)})`
				: ` scale(${scaleX.toFixed(3)},${scaleY.toFixed(3)})`;
	}
	if (hasRot) out += ` rotate(${rotDeg.toFixed(2)}deg)`;
	if (hasSkew) out += ` skewX(${skewXDeg.toFixed(2)}deg)`;
	return out;
}

export function enhancedWordMotion(
	word: Timed,
	currentMs: number,
	opts: Pick<EnhancedWordOpts, 'anim' | 'strength' | 'reducedMotion' | 'index' | 'nextStartMs'>
): WordMotion {
	const rest: WordMotion = { transform: 'translate3d(0,0,0)', blurPx: 0 };
	if (opts.reducedMotion) return rest;
	const { anim, strength } = opts;
	if (anim === 'none' || strength <= 0) return rest;

	const elapsed = currentMs - word.start_ms;
	const index = opts.index ?? 0;
	const hasPrev = index > 0;
	const nextStart = opts.nextStartMs;
	const nextClose = nextStart !== undefined && nextStart - word.end_ms <= 500;

	if (anim === 'slide') {
		if (elapsed <= 0) return { transform: formatTransform(4 * strength, 0), blurPx: 0 };
		if (elapsed >= 280) return rest;
		const t = elapsed / 280;
		const ease = 1 - (1 - t) * (1 - t);
		return {
			transform: formatTransform(4 * strength * (1 - ease), -3 * strength * Math.sin(t * Math.PI)),
			blurPx: 0
		};
	}

	if (anim === 'morph') {
		const dur = clamp(word.end_ms - word.start_ms, 200, 900);
		const releaseLead = 200;
		const releaseStart =
			nextClose && nextStart !== undefined
				? Math.max(dur, nextStart - word.start_ms - 170 - releaseLead)
				: dur;
		const releaseEnd = releaseStart + releaseLead;
		if (hasPrev && elapsed > -170 && elapsed < 0) {
			const a = smoothstep((elapsed + 170) / 170);
			return {
				transform: formatTransform(
					-1.6 * a * strength,
					-0.6 * a * strength,
					clamp(1 - 0.03 * a * strength, 0.75, 1.35),
					clamp(1 + 0.025 * a * strength, 0.75, 1.35),
					0,
					4.5 * a * strength
				),
				blurPx: 1.25 * a * strength
			};
		}
		if (elapsed >= 0 && elapsed < dur) {
			const p = elapsed / dur;
			const bell = Math.sin(p * Math.PI);
			const entry = hasPrev ? 1 : Math.sin(Math.min(1, p * 3) * (Math.PI / 2));
			const c = Math.cos(p * Math.PI);
			const posHalf = Math.max(0, c) * entry;
			const negHalf = Math.min(0, c) * (nextClose ? 1 : 0);
			const handoff = posHalf + negHalf;
			const scaleX = clamp(
				1 + (0.075 * bell - 0.03 * posHalf + 0.025 * negHalf) * strength,
				0.75,
				1.35
			);
			const scaleY = clamp(
				1 + (0.055 * bell + 0.025 * posHalf - 0.02 * negHalf) * strength,
				0.75,
				1.35
			);
			return {
				transform: formatTransform(
					(-1.6 * posHalf - 1.8 * negHalf) * strength,
					(-4.8 * bell - 0.6 * posHalf) * strength,
					scaleX,
					scaleY,
					0,
					4.5 * handoff * strength
				),
				blurPx: (1.25 * posHalf * posHalf + 1.1 * negHalf * negHalf) * strength
			};
		}
		if (nextClose && elapsed >= dur && elapsed < releaseStart) {
			return {
				transform: formatTransform(
					1.8 * strength,
					0,
					clamp(1 - 0.025 * strength, 0.75, 1.35),
					clamp(1 + 0.02 * strength, 0.75, 1.35),
					0,
					-4.5 * strength
				),
				blurPx: 1.1 * strength
			};
		}
		if (nextClose && elapsed >= releaseStart && elapsed < releaseEnd) {
			const r = 1 - (elapsed - releaseStart) / releaseLead;
			const ease = r * r;
			return {
				transform: formatTransform(
					1.8 * ease * strength,
					0,
					clamp(1 - 0.025 * ease * strength, 0.75, 1.35),
					clamp(1 + 0.02 * ease * strength, 0.75, 1.35),
					0,
					-4.5 * ease * strength
				),
				blurPx: 1.1 * ease * strength
			};
		}
		return rest;
	}

	if (anim === 'bloom') {
		const dur = clamp(word.end_ms - word.start_ms, 220, 800);
		const total = dur + 260;
		if (hasPrev && elapsed > -140 && elapsed < 0) {
			const a = smoothstep((elapsed + 140) / 140);
			const sc = clamp(1 - 0.055 * a * strength, 0.75, 1.35);
			return {
				transform: formatTransform(0, 1.5 * a * strength, sc, sc),
				blurPx: 2.0 * a * strength
			};
		}
		if (elapsed >= 0 && elapsed < total) {
			const t = elapsed / total;
			const entry = hasPrev ? Math.max(0, 1 - t / 0.25) : 0;
			const e2 = entry * entry;
			const bloom = Math.sin(t * Math.PI);
			const sc = clamp(1 + (0.085 * bloom - 0.055 * e2) * strength, 0.75, 1.35);
			return {
				transform: formatTransform(0, (-4.0 * bloom + 1.5 * e2) * strength, sc, sc),
				blurPx: 2.0 * e2 * strength
			};
		}
		return rest;
	}

	if (anim === 'cascade') {
		if (elapsed <= -220 || elapsed >= 460) return rest;
		let amp = 0;
		if (!hasPrev) {
			if (elapsed <= 0) return rest;
			const u = elapsed < 110 ? elapsed / 110 : (460 - elapsed) / 350;
			amp = 0.5 * (1 - Math.cos(clamp(u, 0, 1) * Math.PI));
		} else {
			const u = elapsed < 90 ? (elapsed + 220) / 310 : (460 - elapsed) / 370;
			amp = 0.5 * (1 - Math.cos(clamp(u, 0, 1) * Math.PI));
		}
		const sc = clamp(1 + 0.075 * amp * strength, 0.8, 1.35);
		const x = (elapsed < 90 ? -1.4 : 1.4) * Math.sin(amp * Math.PI) * strength;
		return {
			transform: formatTransform(x, -6.0 * amp * strength, sc, sc),
			blurPx: 0
		};
	}

	if (elapsed <= 0) return rest;

	if (anim === 'liquid') {
		if (elapsed >= 560) return rest;
		const t = elapsed / 560;
		const damp = Math.exp(-4.5 * t) * (1 - t);
		const squash = Math.sin(t * Math.PI * 3.5) * damp;
		return {
			transform: formatTransform(
				-2.5 * Math.sin(t * Math.PI * 2) * (1 - t) * strength,
				-5.5 * Math.sin(t * Math.PI) * (1 - t * 0.3) * strength,
				clamp(1 - 0.09 * squash * strength, 0.72, 1.35),
				clamp(1 + 0.12 * squash * strength, 0.72, 1.35)
			),
			blurPx: 0
		};
	}

	if (anim === 'elastic') {
		if (elapsed >= 640) return rest;
		const t = elapsed / 640;
		const rise = Math.sin(Math.min(1, t * 6) * (Math.PI / 2));
		const decay = Math.exp(-3.8 * t) * (1 - t);
		const sc = clamp(1 + 0.11 * rise * decay * Math.cos(t * Math.PI * 4) * strength, 0.75, 1.35);
		const dir = index % 2 === 0 ? 1 : -1;
		return {
			transform: formatTransform(
				0,
				-6.5 * rise * decay * Math.cos(t * Math.PI * 3.5) * strength,
				sc,
				sc,
				dir * 2.8 * Math.sin(t * Math.PI * 3) * decay * strength
			),
			blurPx: 0
		};
	}

	if (anim === 'swing') {
		if (elapsed >= 500) return rest;
		const t = elapsed / 500;
		const dir = index % 2 === 0 ? 1 : -1;
		const sc = clamp(1 + 0.065 * Math.sin(t * Math.PI) * strength, 0.8, 1.3);
		return {
			transform: formatTransform(
				0,
				-4.5 * Math.sin(t * Math.PI) * (1 - t * 0.25) * strength,
				sc,
				sc,
				dir * 4.2 * Math.sin(t * Math.PI * 2) * (1 - t) * strength
			),
			blurPx: 0
		};
	}

	let y = 0;
	if (anim === 'bounce') {
		if (elapsed < 140) {
			const t = elapsed / 140;
			y = -6 * Math.sin(t * (Math.PI / 2));
		} else if (elapsed < 280) {
			const t = (elapsed - 140) / 140;
			y = -6 * (1 - t * t);
		} else if (elapsed < 430) {
			const t = (elapsed - 280) / 150;
			y = -2.6 * Math.sin(t * Math.PI);
		} else if (elapsed < 560) {
			const t = (elapsed - 430) / 130;
			y = -0.9 * Math.sin(t * Math.PI);
		}
	} else if (anim === 'float') {
		const dur = Math.max(220, word.end_ms - word.start_ms);
		if (elapsed < dur) {
			const t = Math.min(1, elapsed / 180);
			y = -4.5 * Math.sin(t * (Math.PI / 2));
		} else if (elapsed < dur + 260) {
			const t = (elapsed - dur) / 260;
			y = -4.5 + 3.3 * Math.sin(t * (Math.PI / 2));
		} else {
			y = -1.2;
		}
	} else if (anim === 'wave') {
		if (elapsed < 700) {
			y = -5.5 * Math.sin(elapsed / 75) * Math.exp(-elapsed / 380);
		}
	} else if (anim === 'pop') {
		if (elapsed < 320) {
			const t = elapsed / 320;
			y = -7 * Math.sin(t * Math.PI) * (1 - t * 0.35);
		}
	}
	return { transform: formatTransform(0, y * strength), blurPx: 0 };
}

export function enhancedWordStyle(word: Timed, currentMs: number, opts: EnhancedWordOpts): string {
	const p = progress(word, currentMs);
	const pct = Math.round(p * 100);
	const isCurrent = p > 0 && p < 1;
	const afterEnd = Math.max(0, currentMs - word.end_ms);
	const { style, glow } = opts;

	const lit =
		style === 'accent'
			? 'color-mix(in oklab, var(--primary) 78%, var(--foreground))'
			: 'var(--foreground)';

	let bg: string;
	if (p <= 0) {
		bg = `linear-gradient(90deg, ${ENHANCED_DIM} 0%, ${ENHANCED_DIM} 100%)`;
	} else if (style === 'aurora' && (p < 1 || afterEnd < 240)) {
		const lead = p < 1 ? p * 100 : 100 + (afterEnd / 240) * 34;
		const c1 = 'var(--primary)';
		const c2 = 'color-mix(in oklab, var(--chart-2) 70%, var(--primary))';
		const tail = p < 1 ? ENHANCED_DIM : lit;
		bg = `linear-gradient(90deg, ${lit} ${clamp(lead - 24, 0, 100).toFixed(1)}%, ${c1} ${clamp(lead - 10, 0, 100).toFixed(1)}%, ${c2} ${clamp(lead, 0, 100).toFixed(1)}%, ${tail} ${clamp(lead + 14, 0, 100).toFixed(1)}%)`;
	} else if (style === 'shimmer' && (p < 1 || afterEnd < 220)) {
		const lead = p < 1 ? p * 100 : 100 + (afterEnd / 220) * 28;
		const core = 'color-mix(in oklab, var(--primary) 55%, var(--foreground))';
		const tail = p < 1 ? ENHANCED_DIM : lit;
		bg = `linear-gradient(90deg, ${lit} ${clamp(lead - 22, 0, 100).toFixed(1)}%, ${core} ${clamp(lead - 11, 0, 100).toFixed(1)}%, var(--primary) ${clamp(lead, 0, 100).toFixed(1)}%, ${tail} ${clamp(lead + 12, 0, 100).toFixed(1)}%)`;
	} else if (style === 'spotlight' && (p < 1 || afterEnd < 280)) {
		if (p < 1) {
			const lead = p * 100;
			const spot = 'color-mix(in oklab, var(--primary) 88%, var(--foreground))';
			bg = `linear-gradient(90deg, ${spot} ${Math.max(0, lead - 14).toFixed(1)}%, ${ENHANCED_DIM} ${Math.min(100, lead + 14).toFixed(1)}%)`;
		} else {
			const mixPct = Math.round((1 - afterEnd / 280) * 88);
			const c = `color-mix(in oklab, var(--primary) ${mixPct}%, var(--foreground))`;
			bg = `linear-gradient(90deg, ${c} 0%, ${c} 100%)`;
		}
	} else if (style === 'morph' && (p < 1 || afterEnd < 200)) {
		const lead = p < 1 ? p * 100 : 100 + (afterEnd / 200) * 28;
		const mid = 'color-mix(in oklab, var(--primary) 45%, var(--foreground))';
		const tail = p < 1 ? ENHANCED_DIM : lit;
		bg = `linear-gradient(105deg, ${lit} ${clamp(lead - 24, 0, 100).toFixed(1)}%, ${mid} ${clamp(lead, 0, 100).toFixed(1)}%, ${tail} ${clamp(lead + 24, 0, 100).toFixed(1)}%)`;
	} else if (p >= 1) {
		bg = `linear-gradient(90deg, ${lit} 0%, ${lit} 100%)`;
	} else if (style === 'word') {
		const mix = `color-mix(in oklab, ${lit} ${pct}%, ${ENHANCED_DIM})`;
		bg = `linear-gradient(90deg, ${mix} 0%, ${mix} 100%)`;
	} else if (style === 'crisp') {
		bg = `linear-gradient(90deg, ${lit} ${pct}%, ${ENHANCED_DIM} ${pct}%)`;
	} else if (style === 'accent') {
		bg = `linear-gradient(90deg, ${lit} ${Math.max(0, pct - 12)}%, var(--primary) ${pct}%, ${ENHANCED_DIM} ${Math.min(100, pct + 12)}%)`;
	} else {
		bg = `linear-gradient(90deg, ${lit} ${Math.max(0, pct - 10)}%, ${ENHANCED_DIM} ${Math.min(100, pct + 10)}%)`;
	}

	const motion = enhancedWordMotion(word, currentMs, opts);
	const filters: string[] = [];
	if (glow > 0 && p > 0) {
		const g = glow / 50;
		const accentGlow =
			style === 'accent' || style === 'aurora' || (style === 'spotlight' && (isCurrent || afterEnd < 200));
		const glowColor = accentGlow ? 'var(--primary)' : 'var(--foreground)';
		const radius = Math.max(2, Math.round((isCurrent ? 8 : 6) * Math.max(0.5, g)));
		const alpha = Math.min(85, Math.round((isCurrent ? 20 + p * 25 : 34) * g));
		filters.push(`drop-shadow(0 0 ${radius}px color-mix(in oklab, ${glowColor} ${alpha}%, transparent))`);
	}
	const filter = filters.length ? filters.join(' ') : 'none';
	return `background-image:${bg};transform:${motion.transform};filter:${filter}`;
}

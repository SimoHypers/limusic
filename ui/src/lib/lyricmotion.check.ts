// Self-check for `lyricmotion.ts`: `node --experimental-strip-types ui/src/lib/lyricmotion.check.ts`
import {
	ENHANCED_FADE_MS,
	LYRICS_ANIMS,
	LYRICS_STYLES,
	enhancedWordFading,
	enhancedWordMotion,
	enhancedWordStyled,
	enhancedWordStyle,
	glowing,
	letters,
	scrollMs,
	sweep
} from './lyricmotion.ts';

function ok(cond: boolean, what: string) {
	if (!cond) throw new Error(`broken: ${what}`);
}

const w = { text: 'glow ', start_ms: 1000, end_ms: 1400 };
ok(sweep(w, 0) === sweep(w, 999), 'before its time a word is one string, so it is not rewritten');
ok(sweep(w, 1400) === sweep(w, 9000), 'after its time too');
ok(sweep(w, 1000) === sweep(w, 0), 'at its start nothing is lit yet');
ok(sweep(w, 1200).includes('calc(50.00% - 0.250em)'), 'half way, the edge straddles the middle');
ok(sweep(w, 1200).includes('calc(50.00% + 0.250em)'), 'and is half an em wide');
ok(sweep({ ...w, end_ms: 1000 }, 1000) === sweep(w, 9000), 'a word with no length is lit once reached');

const note = { text: 'night', start_ms: 0, end_ms: 1500 };
const last = { text: 't', start_ms: 1200, end_ms: 1500 };
ok(!glowing(last, note, 1199), 'a letter not reached has no glow');
ok(glowing(last, note, 1200) && glowing(last, note, 1649), 'glows once reached, a moment past the note');
ok(glowing({ ...last, start_ms: 0, end_ms: 300 }, note, 1400), 'a first letter holds its glow to the end');
ok(!glowing(last, note, 1650), 'then the whole note lets go');

ok(letters(w) === null, 'a short word lights whole');
const held = letters({ text: 'night ', start_ms: 0, end_ms: 1500 })!;
ok(held.map((l) => l.text).join('') === 'night', 'a held word splits into its letters, gap dropped');
ok(held[0].start_ms === 0 && held[4].end_ms === 1500, 'the letters share the word time end to end');
ok(held[1].start_ms === held[0].end_ms, 'with no holes between them');
ok(letters({ text: 'café', start_ms: 0, end_ms: 2000 })!.length === 4, 'an accent stays on its letter');
ok(letters({ text: 'नमस्ते', start_ms: 0, end_ms: 2000 }) === null, 'a joined script lights whole');
ok(letters({ text: 'a', start_ms: 0, end_ms: 2000 }) === null, 'one letter has nothing to split');
ok(letters({ text: 'supercalifragilistic', start_ms: 0, end_ms: 3000 }) === null, 'too many letters');

ok(scrollMs(0, false) === scrollMs(0, true), 'the line scrolled to has one time');
ok(scrollMs(-1, true) < scrollMs(0, false), 'a line ahead of the motion arrives first');
ok(scrollMs(1, false) > scrollMs(0, false), 'a trailing line arrives later');
ok(scrollMs(5, false) > scrollMs(2, false), 'and later the further back it is');
ok(scrollMs(-9, true) === scrollMs(-6, true), 'the lead stops growing');

ok(LYRICS_ANIMS.includes('morph') && LYRICS_ANIMS.includes('liquid'), 'new word animations listed');
ok(LYRICS_STYLES.includes('aurora') && LYRICS_STYLES.includes('spotlight'), 'new highlight styles listed');

const morphWord = { text: 'morph ', start_ms: 1000, end_ms: 1450 };
for (const anim of LYRICS_ANIMS) {
	for (const ms of [700, 920, 1000, 1180, 1450, 1560, 2600]) {
		const m = enhancedWordMotion(morphWord, ms, {
			anim,
			strength: 1,
			index: 1,
			nextStartMs: 1500
		});
		ok(
			!m.transform.includes('NaN') && !m.transform.includes('Infinity') && Number.isFinite(m.blurPx),
			`${anim} stays finite at ${ms}ms`
		);
	}
	const settled = enhancedWordMotion(morphWord, 5000, { anim, strength: 1, index: 1 });
	if (anim !== 'float') {
		ok(settled.transform === 'translate3d(0,0,0)' && settled.blurPx === 0, `${anim} settles back to rest`);
	}
	const reduced = enhancedWordMotion(morphWord, 1150, {
		anim,
		strength: 1.5,
		reducedMotion: true,
		index: 1,
		nextStartMs: 1500
	});
	ok(reduced.transform === 'translate3d(0,0,0)' && reduced.blurPx === 0, `${anim} respects reduced motion`);
}

const morphStartZero = enhancedWordMotion(morphWord, 1000, {
	anim: 'morph',
	strength: 1,
	index: 0,
	nextStartMs: 1500
});
ok(morphStartZero.transform === 'translate3d(0,0,0)' && morphStartZero.blurPx === 0, 'first word enters smoothly');
const morphAnticipate = enhancedWordMotion(morphWord, 930, {
	anim: 'morph',
	strength: 1,
	index: 1,
	nextStartMs: 1500
});
ok(morphAnticipate.transform !== 'translate3d(0,0,0)' && morphAnticipate.blurPx > 0, 'following word anticipates handoff');
const morphMid = enhancedWordMotion(morphWord, 1225, {
	anim: 'morph',
	strength: 1,
	index: 1,
	nextStartMs: 1500
});
ok(morphMid.transform.includes('scale(') && morphMid.blurPx < 0.05, 'morph peaks sharp and scaled');

const cascadePre = enhancedWordMotion(morphWord, 920, { anim: 'cascade', strength: 1, index: 1 });
ok(cascadePre.transform !== 'translate3d(0,0,0)', 'cascade lifts ahead of cue');

ok(!enhancedWordFading(morphWord, 1449), 'a word still being sung is not fading out');
ok(enhancedWordFading(morphWord, 1450), 'the fade starts at its end, when the next line may take over');
ok(enhancedWordFading(morphWord, 1450 + ENHANCED_FADE_MS - 1), 'and runs for the whole window');
ok(!enhancedWordFading(morphWord, 1450 + ENHANCED_FADE_MS), 'then stops');

const shortBloom = { text: 'bloom', start_ms: 1000, end_ms: 1100 };
const bloomMotion = { anim: 'bloom' as const, strength: 1, index: 1 };
ok(enhancedWordStyled(shortBloom, 1100, bloomMotion), 'a word is styled as soon as its line lets go');
ok(
	enhancedWordStyled(shortBloom, 1100 + ENHANCED_FADE_MS + 50, bloomMotion),
	'a finite bloom stays styled past the fade, so its motion can settle'
);
ok(!enhancedWordStyled(shortBloom, 1480, bloomMotion), 'and drops the style when the motion reaches rest');
ok(
	!enhancedWordStyled(shortBloom, 1430, { ...bloomMotion, reducedMotion: true }),
	'reduced motion adds no styling past the fade'
);
const shortWave = { text: 'wave', start_ms: 1000, end_ms: 1100 };
ok(
	enhancedWordStyled(shortWave, 1699, { anim: 'wave', strength: 1, index: 1 }),
	'a wave stays styled through its whole motion'
);
ok(
	!enhancedWordStyled(shortWave, 1700, { anim: 'wave', strength: 1, index: 1 }),
	'and stops when it settles'
);
const shortFloat = { text: 'float', start_ms: 1000, end_ms: 1100 };
ok(
	enhancedWordStyled(shortFloat, 1479, { anim: 'float', strength: 1, index: 1 }),
	'float finishes its transition while styled'
);
ok(
	!enhancedWordStyled(shortFloat, 1480, { anim: 'float', strength: 1, index: 1 }),
	'but its retained offset is not styled forever'
);

const zeroWord = { text: 'snap', start_ms: 1000, end_ms: 1000 };
for (const style of LYRICS_STYLES) {
	for (const ms of [500, 1000, 1200, 1500, 3000]) {
		const css = enhancedWordStyle(morphWord, ms, {
			anim: 'morph',
			style,
			strength: 1,
			glow: 60,
			index: 1,
			nextStartMs: 1500
		});
		ok(!css.includes('NaN') && !css.includes('undefined'), `${style} emits clean CSS at ${ms}ms`);
	}
			const s1 = enhancedWordStyle(morphWord, 2500, { anim: 'morph', style, strength: 1, glow: 50 });
	const s2 = enhancedWordStyle(morphWord, 9000, { anim: 'morph', style, strength: 1, glow: 50 });
	ok(s1 === s2, `${style} reaches a stable settled style`);
	const swept = enhancedWordStyle(morphWord, 1225, {
		anim: 'bloom',
		style,
		strength: 1,
		glow: 0,
		index: 1,
		nextStartMs: 1500
	});
	ok(!swept.includes('blur('), `${style} keeps the per-frame sweep unfiltered`);
	const z = enhancedWordStyle(zeroWord, 1000, { anim: 'elastic', style, strength: 1, glow: 0 });
	ok(!z.includes('NaN'), `${style} handles zero-length word`);
}

console.log('ok');

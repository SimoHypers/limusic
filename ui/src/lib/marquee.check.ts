// Self-check for the marquee's scroll rule: a line that is made of links must be still when the
// pointer arrives, so a click lands where it aimed.
//     node --experimental-strip-types ui/src/lib/marquee.check.ts
//
// Prints "ok" and exits 0, or throws on the first broken invariant. Not imported by the app.
import { MARQUEE_AT_REST, marqueeNext } from './marquee.ts';

function ok(cond: boolean, what: string): void {
	if (!cond) throw new Error(`FAIL: ${what}`);
}

// The rule the player bar's old pause-on-hover existed for: the pointer arriving must not move the
// line, since the artist line and the title are links.
const arrived = marqueeNext(MARQUEE_AT_REST, 'pointerEnter');
ok(!arrived.looping, 'a pointer arriving does not start the scroll, so a click hits what it aimed at');
ok(!arrived.rested, 'and the line is not marked as rested until the pointer has actually stayed');

const dwelt = marqueeNext(arrived, 'dwell');
ok(dwelt.looping, 'a pointer that stays through the dwell starts the scroll');
ok(!dwelt.rested, 'while still on the line, which is not a rest');

const left = marqueeNext(dwelt, 'leave');
ok(!left.looping, 'leaving stops the scroll');
ok(left.rested, 'and parks the line, so it does not replay the track-change passes');

const back = marqueeNext(left, 'pointerEnter');
ok(!back.looping, 'coming back is another dwell, not an instant scroll');

// Focus is deliberate: a keyboard user tabbing into the line gets the whole line, without waiting.
const focused = marqueeNext(MARQUEE_AT_REST, 'focusIn');
ok(focused.looping, 'focus inside the line starts the scroll at once');

const blurred = marqueeNext(focused, 'leave');
ok(!blurred.looping && blurred.rested, 'and leaving it parks it like the pointer does');

// A new track is a new line: parked, and the next hover is a fresh one.
const changed = marqueeNext(left, 'lineChanged');
ok(!changed.looping && !changed.rested, 'a new line starts parked and un-rested');

console.log('ok');

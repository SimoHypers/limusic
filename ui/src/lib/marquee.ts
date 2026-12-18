// The state of one marquee line's scroll, kept out of the component so the rule that matters is
// testable: the line starts moving only after the pointer has rested on it, because several of
// these lines are made of links and a link that slides away under the pointer cannot be clicked.
// `node --experimental-strip-types ui/src/lib/marquee.check.ts`

/** How long the pointer rests on a line before it starts moving. Long enough that a pointer on its
 *  way to a link, or a click that lands on arrival, touches a line that has not moved yet. */
export const MARQUEE_DWELL_MS = 400;

export interface MarqueeState {
	/** The loop is running: the line is scrolling. */
	looping: boolean;
	/** The pointer or focus has been here on this line already, so leaving parks it at the start
	 *  instead of replaying the track-change passes. */
	rested: boolean;
}

export const MARQUEE_AT_REST: MarqueeState = { looping: false, rested: false };

export type MarqueeInput =
	/** The pointer arrived. Starts the dwell; it does not start the loop. */
	| 'pointerEnter'
	/** The dwell elapsed with the pointer still there. */
	| 'dwell'
	/** Focus landed inside the line, which is deliberate: no dwell. */
	| 'focusIn'
	| 'leave'
	/** The line itself changed (a new track): parked, and the next hover is a fresh one. */
	| 'lineChanged';

export const marqueeNext = (state: MarqueeState, input: MarqueeInput): MarqueeState => {
	switch (input) {
		case 'dwell':
		case 'focusIn':
			return { looping: true, rested: state.rested };
		case 'leave':
			return { looping: false, rested: true };
		case 'lineChanged':
			return MARQUEE_AT_REST;
		case 'pointerEnter':
			return { looping: state.looping, rested: state.rested };
	}
};

// Pure state machine for two-finger trackpad horizontal swipe Back/Forward navigation.
// Separated from DOM listeners so `swipe-nav.check.ts` can verify gesture thresholds,
// diagonal tolerance, vertical-scroll rejection, pullback cancellation, and momentum
// cooldowns under plain Node.

export const SWIPE_TRIGGER_PX = 56;
export const SWIPE_REVEAL_PX = 10;
export const SWIPE_IDLE_MS = 150;
export const SWIPE_COOLDOWN_MS = 420;
export const VERTICAL_LOCK_PX = 28;
export const VERTICAL_BREAKOUT_MS = 120;

export type SwipeDirection = 'back' | 'forward';
export type SwipePhase = 'idle' | 'tracking' | 'vertical' | 'blocked' | 'cooldown';

export interface SwipeNavState {
	phase: SwipePhase;
	accumX: number;
	accumY: number;
	lastEventAt: number;
	verticalAt: number;
	cooldownUntil: number;
	lastCooldownAbsDx: number;
}

export interface SwipeStepInput {
	deltaX: number;
	deltaY: number;
	now: number;
	canBack: boolean;
	canForward: boolean;
	blockedByScrollable: boolean;
}

export interface SwipeStepResult {
	action: SwipeDirection | null;
	direction: SwipeDirection | null;
	progress: number;
}

export function createSwipeNavState(): SwipeNavState {
	return {
		phase: 'idle',
		accumX: 0,
		accumY: 0,
		lastEventAt: 0,
		verticalAt: 0,
		cooldownUntil: 0,
		lastCooldownAbsDx: 0
	};
}

export function resetSwipeNavState(state: SwipeNavState): void {
	state.phase = 'idle';
	state.accumX = 0;
	state.accumY = 0;
	state.lastCooldownAbsDx = 0;
}

/**
 * Advance one wheel event in a trackpad gesture.
 *
 * On macOS/Windows/Linux natural trackpad scrolling, swiping two fingers right (Back) emits
 * negative `deltaX` and swiping left (Forward) emits positive `deltaX`.
 *
 * Vertical rejection uses cumulative `accumY` vs `accumX` rather than locking on a single
 * slightly diagonal frame, and allows a decisive horizontal flick to break out of trailing
 * vertical scroll inertia once strong vertical motion has stopped.
 */
export function stepSwipeNav(state: SwipeNavState, input: SwipeStepInput): SwipeStepResult {
	const { deltaX, deltaY, now, canBack, canForward, blockedByScrollable } = input;
	const absDx = Math.abs(deltaX);
	const absDy = Math.abs(deltaY);

	if (state.lastEventAt > 0 && now - state.lastEventAt > SWIPE_IDLE_MS) {
		resetSwipeNavState(state);
	}
	state.lastEventAt = now;

	if (state.phase === 'cooldown') {
		if (now >= state.cooldownUntil && absDx > state.lastCooldownAbsDx + 6) {
			resetSwipeNavState(state);
		} else {
			state.lastCooldownAbsDx = absDx;
			return { action: null, direction: null, progress: 0 };
		}
	}

	if (state.phase === 'blocked') {
		return { action: null, direction: null, progress: 0 };
	}

	if (state.phase === 'vertical') {
		if (absDy > 6) {
			state.verticalAt = now;
			return { action: null, direction: null, progress: 0 };
		}
		if (
			now - state.verticalAt > VERTICAL_BREAKOUT_MS &&
			absDy <= 4 &&
			absDx >= 10 &&
			absDx > absDy * 2.5
		) {
			state.phase = 'tracking';
			state.accumX = 0;
			state.accumY = 0;
		} else {
			return { action: null, direction: null, progress: 0 };
		}
	}

	if (blockedByScrollable && absDx >= 2) {
		state.phase = 'blocked';
		state.accumX = 0;
		state.accumY = 0;
		return { action: null, direction: null, progress: 0 };
	}

	state.accumX += deltaX;
	state.accumY += deltaY;

	// Only lock as vertical when cumulative vertical travel clearly dominates horizontal travel,
	// so slight diagonal drift on touch-down or mid-swipe never aborts a real Back/Forward swipe.
	if (
		Math.abs(state.accumY) > VERTICAL_LOCK_PX &&
		Math.abs(state.accumY) > Math.abs(state.accumX) * 1.35
	) {
		state.phase = 'vertical';
		state.verticalAt = now;
		state.accumX = 0;
		state.accumY = 0;
		return { action: null, direction: null, progress: 0 };
	}

	if (absDx < 0.5) {
		return currentIndicator(state);
	}

	if (state.accumX < 0 && !canBack) {
		state.accumX = 0;
		return { action: null, direction: null, progress: 0 };
	}
	if (state.accumX > 0 && !canForward) {
		state.accumX = 0;
		return { action: null, direction: null, progress: 0 };
	}

	const absAccum = Math.abs(state.accumX);
	if (absAccum >= SWIPE_TRIGGER_PX) {
		const action: SwipeDirection = state.accumX < 0 ? 'back' : 'forward';
		state.phase = 'cooldown';
		state.cooldownUntil = now + SWIPE_COOLDOWN_MS;
		state.lastCooldownAbsDx = absDx;
		state.accumX = 0;
		state.accumY = 0;
		return { action, direction: action, progress: 1 };
	}

	state.phase = 'tracking';
	return currentIndicator(state);
}

function currentIndicator(state: SwipeNavState): SwipeStepResult {
	const absAccum = Math.abs(state.accumX);
	if (absAccum < SWIPE_REVEAL_PX) {
		return { action: null, direction: null, progress: 0 };
	}
	const direction: SwipeDirection = state.accumX < 0 ? 'back' : 'forward';
	const progress = Math.min(1, (absAccum - SWIPE_REVEAL_PX) / (SWIPE_TRIGGER_PX - SWIPE_REVEAL_PX));
	return { action: null, direction, progress };
}

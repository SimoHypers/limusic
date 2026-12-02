// Self-check for two-finger trackpad swipe navigation state machine, run by `pnpm test`.
import {
	SWIPE_COOLDOWN_MS,
	SWIPE_IDLE_MS,
	SWIPE_REVEAL_PX,
	SWIPE_TRIGGER_PX,
	VERTICAL_BREAKOUT_MS,
	createSwipeNavState,
	stepSwipeNav
} from './swipe-nav.ts';

function ok(cond: boolean, what: string): void {
	if (!cond) throw new Error(`FAIL: ${what}`);
}

// 1. Swiping right (negative deltaX) accumulates progress and triggers 'back' once, ignoring momentum tail.
{
	const s = createSwipeNavState();
	const r1 = stepSwipeNav(s, { deltaX: -6, deltaY: 0, now: 1000, canBack: true, canForward: false, blockedByScrollable: false });
	ok(r1.action === null && r1.direction === null, 'below reveal threshold stays hidden');

	const r2 = stepSwipeNav(s, { deltaX: -(SWIPE_REVEAL_PX + 10), deltaY: 1, now: 1020, canBack: true, canForward: false, blockedByScrollable: false });
	ok(r2.action === null && r2.direction === 'back' && r2.progress > 0 && r2.progress < 1, 'mid-swipe shows back indicator');

	const r3 = stepSwipeNav(s, { deltaX: -SWIPE_TRIGGER_PX, deltaY: 0, now: 1040, canBack: true, canForward: false, blockedByScrollable: false });
	ok(r3.action === 'back', 'crossing threshold fires back');

	// Decelerating momentum events shortly after must NOT trigger again, even past cooldownUntil.
	const tail1 = stepSwipeNav(s, { deltaX: -40, deltaY: 0, now: 1100, canBack: true, canForward: false, blockedByScrollable: false });
	const tail2 = stepSwipeNav(s, { deltaX: -20, deltaY: 0, now: 1200, canBack: true, canForward: false, blockedByScrollable: false });
	const tail3 = stepSwipeNav(s, { deltaX: -10, deltaY: 0, now: 1320, canBack: true, canForward: false, blockedByScrollable: false });
	const tail4 = stepSwipeNav(s, { deltaX: -6, deltaY: 0, now: 1450, canBack: true, canForward: false, blockedByScrollable: false });
	ok(
		tail1.action === null && tail2.action === null && tail3.action === null && tail4.action === null,
		'decelerating momentum tail is absorbed'
	);

	// After both idle gap and cooldown, a new gesture can trigger.
	const next = stepSwipeNav(s, {
		deltaX: -SWIPE_TRIGGER_PX,
		deltaY: 0,
		now: 1450 + Math.max(SWIPE_IDLE_MS, SWIPE_COOLDOWN_MS) + 50,
		canBack: true,
		canForward: false,
		blockedByScrollable: false
	});
	ok(next.action === 'back', 'new gesture after cooldown works');
}

// 2. Swiping left (positive deltaX) triggers 'forward' only when canForward is true.
{
	const s = createSwipeNavState();
	const blocked = stepSwipeNav(s, { deltaX: SWIPE_TRIGGER_PX, deltaY: 0, now: 1000, canBack: true, canForward: false, blockedByScrollable: false });
	ok(blocked.action === null && blocked.direction === null, 'forward ignored when canForward is false');

	const okFwd = stepSwipeNav(s, { deltaX: SWIPE_TRIGGER_PX, deltaY: 0, now: 1020, canBack: true, canForward: true, blockedByScrollable: false });
	ok(okFwd.action === 'forward', 'forward fires when canForward is true');
}

// 3. Natural slightly diagonal touch-down does NOT lock out a horizontal swipe.
{
	const s = createSwipeNavState();
	stepSwipeNav(s, { deltaX: -4, deltaY: 6, now: 1000, canBack: true, canForward: false, blockedByScrollable: false });
	stepSwipeNav(s, { deltaX: -14, deltaY: 5, now: 1016, canBack: true, canForward: false, blockedByScrollable: false });
	stepSwipeNav(s, { deltaX: -20, deltaY: 4, now: 1032, canBack: true, canForward: false, blockedByScrollable: false });
	const fired = stepSwipeNav(s, { deltaX: -22, deltaY: 2, now: 1048, canBack: true, canForward: false, blockedByScrollable: false });
	ok(fired.action === 'back', 'slightly diagonal horizontal swipe still triggers back');
}

// 4. Strong vertical scroll locks out wobble, but a decisive horizontal flick breaks out of dying inertia.
{
	const s = createSwipeNavState();
	const vert = stepSwipeNav(s, { deltaX: -10, deltaY: 40, now: 1000, canBack: true, canForward: true, blockedByScrollable: false });
	ok(vert.action === null && vert.direction === null, 'vertical scroll does not reveal');
	const wobble = stepSwipeNav(s, { deltaX: -SWIPE_TRIGGER_PX, deltaY: 0, now: 1050, canBack: true, canForward: true, blockedByScrollable: false });
	ok(wobble.action === null, 'gesture stays locked shortly after strong vertical scroll');

	// Trailing vertical inertia (tiny deltaY) keeps events flowing, then user decisively swipes right.
	stepSwipeNav(s, { deltaX: 0, deltaY: 2, now: 1090, canBack: true, canForward: true, blockedByScrollable: false });
	const breakout = stepSwipeNav(s, {
		deltaX: -SWIPE_TRIGGER_PX,
		deltaY: 1,
		now: 1000 + VERTICAL_BREAKOUT_MS + 20,
		canBack: true,
		canForward: true,
		blockedByScrollable: false
	});
	ok(breakout.action === 'back', 'decisive horizontal swipe breaks out of trailing vertical inertia');
}

// 5. Horizontal scrollable shelf blocks gesture until idle.
{
	const s = createSwipeNavState();
	const shelf = stepSwipeNav(s, { deltaX: -50, deltaY: 0, now: 1000, canBack: true, canForward: true, blockedByScrollable: true });
	ok(shelf.action === null, 'scrollable container blocks gesture');
	const edge = stepSwipeNav(s, { deltaX: -SWIPE_TRIGGER_PX, deltaY: 0, now: 1060, canBack: true, canForward: true, blockedByScrollable: false });
	ok(edge.action === null, 'hitting shelf edge mid-gesture does not navigate');
}

// 6. Pulling back cancels a partial swipe smoothly.
{
	const s = createSwipeNavState();
	stepSwipeNav(s, { deltaX: -36, deltaY: 0, now: 1000, canBack: true, canForward: false, blockedByScrollable: false });
	const pulled = stepSwipeNav(s, { deltaX: 32, deltaY: 0, now: 1020, canBack: true, canForward: false, blockedByScrollable: false });
	ok(pulled.action === null && pulled.direction === null, 'pulling back cancels indicator');
}

console.log('ok');

// Shared session history depth so Titlebar's Back/Forward buttons and two-finger trackpad swipe
// navigation agree on whether back/forward navigation is available.

export const navHistory = $state({
	depth: 0,
	deepest: 0
});

export function recordNavigation(nav: { type: string; delta?: number }): void {
	if (nav.type === 'enter') {
		navHistory.depth = 0;
		navHistory.deepest = 0;
	} else if (nav.delta !== undefined) {
		navHistory.depth = Math.max(0, navHistory.depth + nav.delta);
	} else {
		navHistory.deepest = navHistory.depth += 1;
	}
}

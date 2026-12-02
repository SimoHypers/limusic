<script lang="ts">
	import { onMount } from 'svelte';
	import { appearance } from '$lib/theme.svelte';
	import { navHistory } from '$lib/nav-history.svelte';
	import { ui } from '$lib/player.svelte';
	import {
		SWIPE_IDLE_MS,
		createSwipeNavState,
		resetSwipeNavState,
		stepSwipeNav
	} from '$lib/swipe-nav';

	const swipeState = createSwipeNavState();
	let clearTimer: ReturnType<typeof setTimeout> | undefined;

	function blockedByTarget(target: EventTarget | null, deltaX: number): boolean {
		let el = target instanceof Element ? target : null;
		while (el && el !== document.documentElement) {
			if (
				el.matches(
					'input, textarea, select, [contenteditable="true"], [role="dialog"], [data-swipe-ignore]'
				)
			) {
				return true;
			}
			if (el.scrollWidth > el.clientWidth + 4) {
				const ox = getComputedStyle(el).overflowX;
				if (ox === 'auto' || ox === 'scroll' || ox === 'overlay') {
					if (deltaX < 0 && el.scrollLeft > 2) return true;
					if (deltaX > 0 && el.scrollLeft + el.clientWidth < el.scrollWidth - 2) return true;
				}
			}
			el = el.parentElement;
		}
		return false;
	}

	function scheduleClear() {
		clearTimeout(clearTimer);
		clearTimer = setTimeout(() => {
			resetSwipeNavState(swipeState);
		}, SWIPE_IDLE_MS);
	}

	onMount(() => {
		const onWheel = (e: WheelEvent) => {
			if (
				!appearance.swipeNavigation ||
				ui.theaterOpen ||
				ui.settingsOpen ||
				e.ctrlKey ||
				e.metaKey ||
				e.altKey ||
				e.shiftKey
			) {
				return;
			}
			// Ignore discrete line/page mouse wheels; trackpad swipes arrive in pixel mode.
			if (e.deltaMode !== 0) return;

			const res = stepSwipeNav(swipeState, {
				deltaX: e.deltaX,
				deltaY: e.deltaY,
				now: performance.now(),
				canBack: navHistory.depth > 0,
				canForward: navHistory.depth < navHistory.deepest,
				blockedByScrollable: blockedByTarget(e.target, e.deltaX)
			});

			if (res.action) {
				clearTimeout(clearTimer);
				if (res.action === 'back') history.back();
				else history.forward();
				return;
			}

			if (swipeState.phase !== 'idle') {
				scheduleClear();
			} else {
				clearTimeout(clearTimer);
			}
		};

		window.addEventListener('wheel', onWheel, { passive: true });
		return () => {
			window.removeEventListener('wheel', onWheel);
			clearTimeout(clearTimer);
		};
	});
</script>

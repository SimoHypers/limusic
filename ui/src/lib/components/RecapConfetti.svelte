<script lang="ts">
	// One burst of confetti over a Recap slide: small pieces falling once and gone, no loop. Not
	// drawn at all under reduced motion.
	import { MediaQuery } from 'svelte/reactivity';

	let { colors }: { colors: string[] } = $props();
	const reduced = new MediaQuery('prefers-reduced-motion: reduce');
	const pieces = Array.from({ length: 48 }, (_, i) => {
		const w = 6 + Math.random() * 8;
		const round = Math.random() < 0.3;
		return {
			left: Math.random() * 100,
			delay: Math.random() * 0.6,
			dur: 1.8 + Math.random() * 1.6,
			dx: Math.random() * 24 - 12,
			rot: Math.random() * 900 - 450,
			w,
			h: round ? w : w * 1.7,
			round,
			color: colors[i % colors.length]
		};
	});
</script>

{#if !reduced.current}
	<div class="pointer-events-none absolute inset-0 z-30 overflow-hidden" aria-hidden="true">
		{#each pieces as p, i (i)}
			<i
				class="piece"
				style="left:{p.left}%;width:{p.w}px;height:{p.h}px;background:{p.color};border-radius:{p.round
					? '50%'
					: '2px'};--dx:{p.dx}vw;--rot:{p.rot}deg;animation-duration:{p.dur}s;animation-delay:{p.delay}s"
			></i>
		{/each}
	</div>
{/if}

<style>
	.piece {
		position: absolute;
		top: -4%;
		animation-name: fall;
		animation-timing-function: cubic-bezier(0.3, 0.4, 0.6, 1);
		animation-fill-mode: both;
	}
	@keyframes fall {
		to {
			translate: var(--dx) 112vh;
			rotate: var(--rot);
		}
	}
</style>

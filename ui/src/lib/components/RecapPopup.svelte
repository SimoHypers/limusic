<!--
	Home's one-time nudge toward the year's Recap, for people who never open the stats page. It
	shows once per Recap year, when that year has a play in it: marked seen the moment it appears,
	or when the Recap is opened from anywhere, so every later launch leaves it to the stats banner.
	The Recap's own lime and ink, as on that banner, so no theme can hide the words.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { fly } from 'svelte/transition';
	import { cubicOut } from 'svelte/easing';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { ArrowRight01Icon, Cancel01Icon } from '@hugeicons/core-free-icons';
	import * as api from '$lib/api';
	import { playback, ui } from '$lib/player.svelte';
	import { RECAP_SEEN_KEY, recapYear, yearWindow } from '$lib/recap';
	import { thumb } from '$lib/thumb';
	import { t } from '$lib/i18n.svelte';

	let { open = $bindable(false) }: { open?: boolean } = $props();

	const year = recapYear();
	let covers = $state<string[]>([]);

	onMount(() => {
		if (year === null || localStorage.getItem(RECAP_SEEN_KEY) === String(year)) return;
		let alive = true;
		api.listeningStats(...yearWindow(year), 3).then(
			(s) => {
				// Left Home before the answer, or opened the Recap meanwhile: not shown, not spent.
				if (!alive || !s.topSongs.length || localStorage.getItem(RECAP_SEEN_KEY) === String(year))
					return;
				localStorage.setItem(RECAP_SEEN_KEY, String(year));
				covers = [...new Set(s.topSongs.map((x) => x.song.thumbnail).filter((u): u is string => !!u))];
				open = true;
			},
			() => {} // a nudge: the stats banner is still there
		);
		return () => (alive = false);
	});
</script>

{#if open}
	<!-- Clears the player bar like Home's back-to-top button, which hides while this is up.
	     z-10 keeps it under the queue/lyrics overlays. -->
	<section
		transition:fly={{ y: 16, duration: 220, easing: cubicOut }}
		aria-label={t('recap.banner_title', { year: year ?? '' })}
		class="fixed right-6 z-10 w-80 rounded-2xl bg-[#B8F53A] p-4 text-[#0D0B14] shadow-lg {playback.now
			? 'bottom-24'
			: 'bottom-6'}"
	>
		<button
			type="button"
			onclick={() => (open = false)}
			aria-label={t('a11y.close')}
			class="absolute right-2 top-2 grid size-7 cursor-pointer place-items-center rounded-full hover:bg-[#0D0B14]/10"
		>
			<HugeiconsIcon icon={Cancel01Icon} class="size-4" />
		</button>
		<div class="flex items-center gap-3 pr-6">
			{#if covers.length}
				<div class="relative h-12 shrink-0" style="width:{48 + (covers.length - 1) * 12}px" aria-hidden="true">
					{#each covers as src, i (src)}
						<div
							class="absolute top-0 size-12 bg-white p-1 pb-2 shadow-md"
							style="left:{i * 12}px;rotate:{[-8, 2, 10][i]}deg;z-index:{3 - i}"
						>
							<img src={thumb(src, 120)} alt="" draggable="false" class="aspect-square w-full object-cover" />
						</div>
					{/each}
				</div>
			{/if}
			<div class="text-lg font-black leading-tight tracking-tight">
				{t('recap.banner_title', { year: year ?? '' })}
			</div>
		</div>
		<p class="mt-3 text-sm font-medium opacity-75">{t('recap.banner_body')}</p>
		<button
			type="button"
			onclick={() => {
				open = false;
				ui.recapOpen = true;
			}}
			class="mt-4 inline-flex cursor-pointer items-center gap-1.5 rounded-full bg-[#0D0B14] px-4 py-2 text-sm font-bold text-[#B8F53A]"
		>
			{t('recap.open')}
			<HugeiconsIcon icon={ArrowRight01Icon} class="size-4" />
		</button>
	</section>
{/if}

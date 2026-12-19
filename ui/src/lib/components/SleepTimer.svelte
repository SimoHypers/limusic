<script lang="ts">
	// The sleep timer: pause after a while, or when the playing track ends. Rust owns the countdown
	// (`set_sleep_timer`), so it runs on with this window closed to the tray; this only shows it.
	import { onMount } from 'svelte';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { Moon02Icon, Tick02Icon } from '@hugeicons/core-free-icons';
	import * as Popover from '$lib/components/ui/popover';
	import * as api from '$lib/api';
	import { t } from '$lib/i18n.svelte';

	let { class: klass = '' }: { class?: string } = $props();

	const MINUTES = [5, 15, 30, 45, 60];

	let open = $state(false);
	let timer = $state<api.SleepTimer>(null);
	let now = $state(Date.now());

	onMount(() => {
		api.getSleepTimer().then((v) => (timer = v));
		const un = api.onSleepTimer((v) => (timer = v));
		// Minute granularity is all the label shows; a few seconds' lag is fine.
		const tick = setInterval(() => (now = Date.now()), 5000);
		return () => {
			un.then((f) => f());
			clearInterval(tick);
		};
	});

	const left = $derived(
		timer && 'endsAt' in timer ? Math.max(1, Math.ceil((timer.endsAt - now) / 60_000)) : null
	);
	const status = $derived(
		timer === null
			? t('player.sleep_timer')
			: left !== null
				? t('player.sleep_timer_left', { minutes: left })
				: t('player.sleep_timer_end_of_track')
	);

	function set(minutes: number | null, endOfTrack = false) {
		api.setSleepTimer(minutes, endOfTrack);
		open = false;
	}
</script>

{#snippet row(label: string, active: boolean, pick: () => void)}
	<button
		type="button"
		class="flex w-full cursor-pointer items-center rounded-lg px-2.5 py-1.5 text-left text-sm hover:bg-foreground/10 {active
			? 'font-semibold text-primary'
			: ''}"
		onclick={pick}
	>
		{label}
		{#if active}
			<HugeiconsIcon icon={Tick02Icon} class="ml-auto h-4 w-4" />
		{/if}
	</button>
{/snippet}

<Popover.Root bind:open>
	<Popover.Trigger
		class="inline-flex size-8 cursor-pointer items-center justify-center rounded-md transition hover:bg-muted aria-expanded:bg-muted {timer
			? 'text-primary'
			: 'text-muted-foreground hover:text-foreground'} {klass}"
		aria-label={status}
		title={status}
	>
		<HugeiconsIcon icon={Moon02Icon} class="h-5 w-5" />
	</Popover.Trigger>
	<Popover.Content side="top" sideOffset={8} class="w-48 gap-0 p-1.5">
		<p class="px-2.5 pb-1.5 pt-1 text-xs font-medium text-muted-foreground">{status}</p>
		{#each MINUTES as m (m)}
			{@render row(t('player.sleep_timer_minutes', { minutes: m }), false, () => set(m))}
		{/each}
		{@render row(
			t('player.sleep_timer_end_of_track'),
			timer !== null && 'endOfTrack' in timer,
			() => set(null, true)
		)}
		{#if timer}
			{@render row(t('player.sleep_timer_off'), false, () => set(null))}
		{/if}
	</Popover.Content>
</Popover.Root>

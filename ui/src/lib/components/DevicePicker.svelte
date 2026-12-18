<script lang="ts">
	// Where the music plays, Spotify Connect style: this desktop or a linked device. Picking one
	// moves what plays there, where it is (src-tauri/src/devicelink.rs).
	import { untrack } from 'svelte';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import {
		ArrowRight01Icon,
		ComputerIcon,
		ComputerPhoneSyncIcon,
		PlusSignIcon,
		Settings02Icon,
		SmartPhone01Icon,
		VolumeHighIcon
	} from '@hugeicons/core-free-icons';
	import * as Popover from '$lib/components/ui/popover';
	import { Button } from '$lib/components/ui/button';
	import * as api from '$lib/api';
	import { link } from '$lib/link.svelte';
	import { playback, toast, ui } from '$lib/player.svelte';
	import { SYSTEM_DEFAULT, deviceOptions, type AudioDeviceState } from '$lib/audio-devices';
	import { t } from '$lib/i18n.svelte';

	let open = $state(false);
	/// The outputs, behind the computer row's arrow: a second, smaller popover beside this one, which
	/// stays open under it so choosing speakers never costs a second click on the way back.
	let audioOpen = $state(false);
	let audioOutput = $state<AudioDeviceState | null>(null);

	const audioOptions = $derived(
		deviceOptions(
			audioOutput?.devices ?? [],
			t('settings.general.audio_output_default'),
			audioOutput?.default ?? ''
		)
	);

	async function refreshAudio() {
		try {
			audioOutput = await api.getAudioDevices();
		} catch (e) {
			console.warn(e);
		}
	}

	/// The same `audio_device` setting, applied at once.
	async function pickAudio(value: string) {
		if (!audioOutput || value === audioOutput.active) return;
		audioOutput = { ...audioOutput, active: value };
		try {
			await api.setSetting('audio_device', value);
		} catch (e) {
			toast.error(String(e));
			void refreshAudio();
		}
	}

	// Read the list when the arrow first opens it: a headset paired since the last time belongs here.
	$effect(() => {
		if (!audioOpen) return;
		untrack(() => void refreshAudio());
	});
	// This popover closing takes its smaller one with it.
	$effect(() => {
		if (!open) audioOpen = false;
	});

	$effect(() => {
		const sub = api.onAudioDevicesChanged((s) => (audioOutput = s));
		return () => void sub.then((u) => u());
	});

	const here = $derived(!link.remote);
	const remotePlayer = $derived(link.remote ? link.player : null);
	const label = $derived(
		remotePlayer
			? link.isPlaying
				? t('player.link_playing_on', { name: remotePlayer.name })
				: t('player.link_paused_on', { name: remotePlayer.name })
			: t('player.devices')
	);

	async function playOn(deviceId: string) {
		open = false;
		try {
			await api.linkPlayOn(deviceId);
		} catch (e) {
			toast.error(String(e));
		}
	}

	function linkPhone() {
		open = false;
		ui.settingsFocus = 'devices';
		ui.settingsOpen = true;
	}

	const deviceStatus = (d: api.LinkDevice) => {
		if (!d.online) return t('settings.devices.offline');
		if (link.player?.id === d.id) return link.isPlaying ? t('settings.devices.playing') : t('player.devices_paused');
		return t('settings.devices.online');
	};
</script>

	{#snippet row(icon: typeof ComputerIcon, name: string, status: string, active: boolean, disabled: boolean, pick: () => void)}
		<button
			class="flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left transition enabled:cursor-pointer disabled:opacity-50 {active
				? 'bg-primary/10'
				: 'enabled:hover:bg-foreground/10'}"
			{disabled}
			aria-current={active}
			onclick={pick}
		>
			<span
				class="flex size-8 shrink-0 items-center justify-center rounded-md {active
					? 'bg-primary/15 text-primary'
					: 'bg-muted text-muted-foreground'}"
			>
				<HugeiconsIcon {icon} class="size-4" />
			</span>
			<span class="min-w-0 flex-1">
				<span class="block truncate text-sm font-medium {active ? 'text-primary' : ''}">{name}</span>
				<span class="block truncate text-xs text-muted-foreground">{status}</span>
			</span>
			{#if active}<HugeiconsIcon icon={VolumeHighIcon} class="size-4 shrink-0 text-primary" />{/if}
		</button>
	{/snippet}

<Popover.Root bind:open>
	<!-- While the bar is another device's remote, the button names that device: the only marker
	     that this bar is not playing here. One trigger whose contents change, never two in an
	     if/else: bits-ui keeps a single trigger node per popover, and the one unmounting on a
	     handover clears it after the new one set it, so the popover stopped opening.
	     No title: on Hyprland and niri the GTK tooltip opens under the pointer at the bottom
	     edge, the hover drops, the tooltip hides, and it loops into a flicker. -->
	<Popover.Trigger
		class={remotePlayer
			? 'inline-flex h-8 max-w-44 cursor-pointer items-center gap-1.5 rounded-full bg-primary/15 px-3 text-xs font-medium text-primary transition hover:bg-primary/25'
			: `inline-flex size-8 cursor-pointer items-center justify-center rounded-md transition hover:bg-muted ${here
					? 'text-muted-foreground hover:text-foreground'
					: 'text-primary'}`}
		aria-label={label}
	>
		{#if remotePlayer}
			<HugeiconsIcon icon={SmartPhone01Icon} class="size-4 shrink-0" />
			<span class="truncate">{remotePlayer.name}</span>
		{:else}
			<HugeiconsIcon icon={ComputerPhoneSyncIcon} class="h-5 w-5" />
		{/if}
	</Popover.Trigger>
	<Popover.Content
		side="top"
		align="end"
		sideOffset={10}
		class="gap-0 overflow-hidden p-0 {audioOpen ? 'w-[34rem]' : 'w-80'} max-w-[calc(100vw-2rem)]"
	>
		<!-- Two columns: the list, then the outputs flush against its right edge. This panel hangs off
		     the bar's rightmost button, so a panel opened outside it has nowhere to go but left; the
		     outputs get room by taking the right-hand column and pushing the list over. The open width
		     is the two columns added up (w-80 is 20rem, w-56 is 14rem): widen one, widen this. -->
		<div class="flex items-stretch">
			<div class="w-80 max-w-[calc(100vw-2rem)] shrink-0">
				<div class="flex items-start gap-3 border-b px-4 pb-3 pt-3.5">
					<div class="min-w-0 flex-1">
						<p class="font-heading text-sm font-semibold">{t('player.devices_title')}</p>
						<p class="mt-0.5 text-xs leading-relaxed text-muted-foreground">
							{t('player.devices_hint')}
						</p>
					</div>
					<Button
						variant="ghost"
						size="icon-sm"
						class="-mr-1.5 -mt-1 shrink-0 text-muted-foreground"
						aria-label={t('player.devices_settings')}
						title={t('player.devices_settings')}
						onclick={linkPhone}
					>
						<HugeiconsIcon icon={Settings02Icon} class="h-4 w-4" />
					</Button>
				</div>
				<div class="flex flex-col gap-0.5 p-1.5">
					<!-- This computer, with the outputs behind its arrow: a second column of this same
					     panel, not a second page of it. The arrow is a sibling of the row's button,
					     never inside it: a button in a button is not a control a browser will send. -->
					<div
						class="flex items-center rounded-lg transition {here
							? 'bg-primary/10'
							: 'hover:bg-foreground/10'}"
					>
						<button
							class="flex min-w-0 flex-1 cursor-pointer items-center gap-3 px-2.5 py-2 text-left"
							aria-current={here}
							onclick={() => (here ? (open = false) : playOn(''))}
						>
							<span
								class="flex size-8 shrink-0 items-center justify-center rounded-md {here
									? 'bg-primary/15 text-primary'
									: 'bg-muted text-muted-foreground'}"
							>
								<HugeiconsIcon icon={ComputerIcon} class="size-4" />
							</span>
							<span class="min-w-0 flex-1">
								<span class="block truncate text-sm font-medium {here ? 'text-primary' : ''}"
									>{t('player.this_computer')}</span
								>
								<span class="block truncate text-xs text-muted-foreground"
									>{here && playback.now
										? playback.paused
											? t('player.devices_paused')
											: t('player.devices_playing_here')
										: t('player.devices_this_computer_hint')}</span
								>
							</span>
							{#if here}
								<HugeiconsIcon icon={VolumeHighIcon} class="size-4 shrink-0 text-primary" />
							{/if}
						</button>
						<button
							class="me-0.5 flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition hover:bg-foreground/10 hover:text-foreground"
							aria-label={t('settings.general.audio_output')}
							aria-expanded={audioOpen}
							onclick={() => (audioOpen = !audioOpen)}
						>
							<HugeiconsIcon
								icon={ArrowRight01Icon}
								class="size-3.5 transition-transform duration-200 {audioOpen ? 'rotate-180' : ''}"
							/>
						</button>
					</div>
					{#each link.devices as d (d.id)}
						{@render row(
							SmartPhone01Icon,
							d.name,
							deviceStatus(d),
							!here && link.player?.id === d.id,
							!d.online,
							() => (!here && link.player?.id === d.id ? (open = false) : playOn(d.id))
						)}
					{/each}
				</div>
				<div class="border-t p-1.5">
					<button
						class="flex w-full cursor-pointer items-center gap-3 rounded-lg px-2.5 py-2 text-left text-sm text-muted-foreground transition hover:bg-foreground/10 hover:text-foreground"
						onclick={linkPhone}
					>
						<span class="flex size-8 shrink-0 items-center justify-center">
							<HugeiconsIcon icon={PlusSignIcon} class="size-4" />
						</span>
						{link.devices.length
							? t('settings.devices.link_another')
							: t('settings.devices.link_phone')}
					</button>
				</div>
			</div>
			{#if audioOpen}
				<div class="flex w-56 shrink-0 flex-col border-l">
					<div class="border-b px-3.5 pb-2.5 pt-3">
						<p class="font-heading text-sm font-semibold">{t('settings.general.audio_output')}</p>
					</div>
					<div class="flex flex-col gap-0.5 p-1.5">
						{#each audioOptions as opt (opt.value)}
							{@const active = opt.value === (audioOutput?.active ?? SYSTEM_DEFAULT)}
							<button
								class="flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-2 py-1.5 text-left transition {active
									? 'bg-primary/10'
									: 'hover:bg-foreground/10'}"
								aria-current={active}
								onclick={() => void pickAudio(opt.value)}
							>
								<span
									class="flex size-7 shrink-0 items-center justify-center rounded-md {active
										? 'bg-primary/15 text-primary'
										: 'bg-muted text-muted-foreground'}"
								>
									<HugeiconsIcon icon={VolumeHighIcon} class="size-3.5" />
								</span>
								<span class="min-w-0 flex-1">
									<span class="block truncate text-xs font-medium {active ? 'text-primary' : ''}"
										>{opt.label}</span
									>
									{#if active}
										<span class="block truncate text-[11px] text-muted-foreground"
											>{t('player.devices_playing_here')}</span
										>
									{/if}
								</span>
							</button>
						{/each}
					</div>
					{#if audioOutput && audioOutput.preferred !== SYSTEM_DEFAULT && audioOutput.preferred !== audioOutput.active}
						<p class="border-t px-3.5 py-2.5 text-[11px] leading-relaxed text-muted-foreground">
							{t('settings.general.audio_output_missing')}
						</p>
					{/if}
				</div>
			{/if}
		</div>
	</Popover.Content>
</Popover.Root>

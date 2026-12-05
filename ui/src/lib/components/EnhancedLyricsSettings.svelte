<script lang="ts">
	// Enhanced lyrics (#591), in Playback ▸ Lyrics above the sources, and only there. The tuning rows
	// only exist while the switch is on, and each slider carries a reset to its default.
	import { untrack, type Snippet } from 'svelte';
	import { MediaQuery } from 'svelte/reactivity';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { ArrowTurnBackwardIcon, PauseIcon, PlayIcon } from '@hugeicons/core-free-icons';
	import { Button } from '$lib/components/ui/button';
	import { Switch } from '$lib/components/ui/switch';
	import { Slider } from '$lib/components/ui/slider';
	import { t, type TranslationKey } from '$lib/i18n.svelte';
	import { enhancedWordStyle } from '$lib/lyricmotion';
	import {
		LYRICS_ANIMS,
		LYRICS_DEFAULTS,
		LYRICS_STYLES,
		appearance,
		setAppearance
	} from '$lib/theme.svelte';

	/** Only the sliders get a reset: a switch or a segmented pick is undone in one click anyway. */
	type Key = 'lyricsAnimStrength' | 'lyricsGlow';

	const PREVIEW_WORDS = [
		{ text: 'Feel ', start_ms: 200, end_ms: 650 },
		{ text: 'the ', start_ms: 650, end_ms: 950 },
		{ text: 'music ', start_ms: 950, end_ms: 1500 },
		{ text: 'morph', start_ms: 1500, end_ms: 2150 }
	];
	const PREVIEW_LOOP_MS = 2700;
	const reducedMotion = new MediaQuery('prefers-reduced-motion: reduce');
	let previewMs = $state(1300);
	let previewPlaying = $state(true);
	let previewEl = $state<HTMLElement>();
	let previewInView = $state(true);
	const previewRunning = $derived(previewPlaying && !reducedMotion.current);

	$effect(() => {
		const el = previewEl;
		if (!el) return;
		const io = new IntersectionObserver(([entry]) => (previewInView = entry.isIntersecting));
		io.observe(el);
		return () => io.disconnect();
	});

	$effect(() => {
		if (!appearance.enhancedLyrics || reducedMotion.current) {
			previewMs = 1300;
			return;
		}
		if (!previewPlaying || !previewInView) return;
		const origin = performance.now() - untrack(() => previewMs);
		let frame = requestAnimationFrame(function tick(now) {
			previewMs = (now - origin) % PREVIEW_LOOP_MS;
			frame = requestAnimationFrame(tick);
		});
		return () => cancelAnimationFrame(frame);
	});
</script>

{#snippet row(o: { title: string; desc: string; badge?: string; control?: Snippet; below?: Snippet })}
	<div data-setting-row class="px-4 py-3.5">
		<div class="flex items-center justify-between gap-6">
			<div class="min-w-0">
				<div class="flex items-center gap-2">
					<span class="text-sm font-medium">{o.title}</span>
					{#if o.badge}
						<span
							class="rounded-full bg-primary/12 px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-primary"
						>
							{o.badge}
						</span>
					{/if}
				</div>
				<p class="mt-1 max-w-prose text-xs leading-relaxed text-muted-foreground">{o.desc}</p>
			</div>
			{#if o.control}
				<div class="flex shrink-0 items-center gap-1">{@render o.control()}</div>
			{/if}
		</div>
		{#if o.below}
			<div class="mt-3">{@render o.below()}</div>
		{/if}
	</div>
{/snippet}

<!-- Always shown, disabled at the default: hiding it left a gap that pushed the percentage in. Same
     icon as Appearance's tint and roundness resets. -->
{#snippet reset(key: Key)}
	<Button
		variant="ghost"
		size="icon-sm"
		class="text-muted-foreground"
		disabled={appearance[key] === LYRICS_DEFAULTS[key]}
		aria-label={t('common.reset')}
		title={t('common.reset')}
		onclick={() => setAppearance({ [key]: LYRICS_DEFAULTS[key] })}
	>
		<HugeiconsIcon icon={ArrowTurnBackwardIcon} size={15} strokeWidth={2} />
	</Button>
{/snippet}

<!-- Segmented, like audio quality: one exclusive choice. Wraps rather than overflowing when a
     translation runs long. -->
{#snippet segmented(key: 'lyricsAnim' | 'lyricsStyle', options: readonly string[], prefix: string)}
	<div class="inline-flex max-w-full flex-wrap gap-0.5 rounded-lg bg-muted p-0.5">
		{#each options as opt (opt)}
			<button
				type="button"
				onclick={() => setAppearance({ [key]: opt })}
				aria-pressed={appearance[key] === opt}
				class="cursor-pointer rounded-md px-3 py-1.5 text-xs font-medium transition-colors {appearance[
					key
				] === opt
					? 'bg-background text-foreground shadow-sm'
					: 'text-muted-foreground hover:text-foreground'}"
			>
				{t(`${prefix}${opt}` as TranslationKey)}
			</button>
		{/each}
	</div>
{/snippet}

{#snippet percent(key: 'lyricsAnimStrength' | 'lyricsGlow')}
	<span class="w-9 text-right font-mono text-xs text-muted-foreground tabular-nums">
		{appearance[key]}%
	</span>
	{@render reset(key)}
{/snippet}

{#snippet slider(key: 'lyricsAnimStrength' | 'lyricsGlow', label: string, min: number, max: number)}
	<Slider
		type="single"
		aria-label={label}
		{min}
		{max}
		step={5}
		value={appearance[key]}
		onValueChange={(v: number) => setAppearance({ [key]: v })}
	/>
{/snippet}

{#snippet enabledSwitch()}<Switch
		aria-label={t('settings.themes.enhanced_lyrics')}
		checked={appearance.enhancedLyrics}
		onCheckedChange={(on) => setAppearance({ enhancedLyrics: on })}
	/>{/snippet}
{#snippet lineSyncSwitch()}<Switch
		aria-label={t('settings.themes.enhanced_lyrics_line_sync')}
		checked={appearance.enhancedLyricsLineSync}
		onCheckedChange={(on) => setAppearance({ enhancedLyricsLineSync: on })}
	/>{/snippet}
{#snippet animPicker()}{@render segmented('lyricsAnim', LYRICS_ANIMS, 'settings.themes.lyrics_anim_')}{/snippet}
{#snippet stylePicker()}{@render segmented('lyricsStyle', LYRICS_STYLES, 'settings.themes.lyrics_style_')}{/snippet}
{#snippet strengthValue()}{@render percent('lyricsAnimStrength')}{/snippet}
{#snippet strengthSlider()}{@render slider('lyricsAnimStrength', t('settings.themes.lyrics_anim_strength'), 25, 200)}{/snippet}
{#snippet glowValue()}{@render percent('lyricsGlow')}{/snippet}
{#snippet glowSlider()}{@render slider('lyricsGlow', t('settings.themes.lyrics_glow'), 0, 100)}{/snippet}

<div class="divide-y divide-border/60 overflow-hidden rounded-xl border bg-card">
	{@render row({
		title: t('settings.themes.enhanced_lyrics'),
		badge: t('settings.themes.experimental'),
		desc: t('settings.themes.enhanced_lyrics_hint'),
		control: enabledSwitch
	})}
	{#if appearance.enhancedLyrics}
		<!-- Tinted, so the tuning reads as belonging to the switch above it. -->
		<div class="divide-y divide-border/60 bg-muted/25">
			<div class="px-4 py-3">
				<div class="mb-2 flex items-center justify-between gap-2">
					<p class="text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
						{t('settings.themes.lyrics_preview')}
					</p>
					<Button
						variant="ghost"
						size="icon-xs"
						class="text-muted-foreground"
						disabled={reducedMotion.current}
						aria-label={t(previewRunning ? 'player.pause' : 'player.play')}
						title={t(previewRunning ? 'player.pause' : 'player.play')}
						onclick={() => (previewPlaying = !previewPlaying)}
					>
						<HugeiconsIcon
							icon={previewRunning ? PauseIcon : PlayIcon}
							size={14}
							strokeWidth={2}
						/>
					</Button>
				</div>
				<div
					bind:this={previewEl}
					class="flex min-h-11 items-center justify-center rounded-lg border border-border/50 bg-background/60 px-4 py-2.5 font-heading text-lg font-bold tracking-tight"
				>
					<span class="inline-flex flex-wrap items-baseline justify-center gap-x-[0.26em]">
						{#each PREVIEW_WORDS as word, idx (idx)}
							<span
								class="inline-block bg-clip-text text-transparent [-webkit-text-fill-color:transparent]"
								style={enhancedWordStyle(word, previewMs, {
									anim: appearance.lyricsAnim,
									style: appearance.lyricsStyle,
									strength: appearance.lyricsAnimStrength / 100,
									glow: appearance.lyricsGlow,
									reducedMotion: reducedMotion.current,
									index: idx,
									nextStartMs: PREVIEW_WORDS[idx + 1]?.start_ms
								})}>{word.text.trimEnd()}</span
							>
						{/each}
					</span>
				</div>
			</div>
			{@render row({
				title: t('settings.themes.enhanced_lyrics_line_sync'),
				desc: t('settings.themes.enhanced_lyrics_line_sync_hint'),
				control: lineSyncSwitch
			})}
			{@render row({
				title: t('settings.themes.lyrics_anim'),
				desc: t('settings.themes.lyrics_anim_hint'),
				below: animPicker
			})}
			{@render row({
				title: t('settings.themes.lyrics_style'),
				desc: t('settings.themes.lyrics_style_hint'),
				below: stylePicker
			})}
			{@render row({
				title: t('settings.themes.lyrics_anim_strength'),
				desc: t('settings.themes.lyrics_anim_strength_hint'),
				control: strengthValue,
				below: strengthSlider
			})}
			{@render row({
				title: t('settings.themes.lyrics_glow'),
				desc: t('settings.themes.lyrics_glow_hint'),
				control: glowValue,
				below: glowSlider
			})}
		</div>
	{/if}
</div>

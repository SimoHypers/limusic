<script lang="ts">
	import type { Snippet } from 'svelte';
	import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/svelte';
	import {
		FavouriteIcon,
		PauseIcon,
		PlayIcon,
		PlayListAddIcon,
		ThumbsDownIcon,
		ThumbsUpIcon,
		VolumeHighIcon
	} from '@hugeicons/core-free-icons';
	import LogoMark from './LogoMark.svelte';
	import * as api from '$lib/api';
	import type { SongItem } from '$lib/api';
	import { coverRungs, isMissingThumb, nextRung } from '$lib/thumb';
	import { SuggestedIcon } from '$lib/shuffleIcons';
	import { lt } from '$lib/lt.svelte';
	import { goto } from '$app/navigation';
	import { anySaved, isLiked, openAddManyToPlaylist, playback, ratingOf, savedPlaylists, toast, toggleRating } from '$lib/player.svelte';
	import { addedLabel, addedTitle, CELL, END, TITLE, type TrackColumn } from '$lib/trackcolumns';
	import { tagOf } from '$lib/stats';
	import { myPlays } from './TrackColumns.svelte';
	import SavedInPlaylists from './SavedInPlaylists.svelte';
	import TrackMenu from './TrackMenu.svelte';
	import ArtistLine from './ArtistLine.svelte';
	import ExplicitIcon from './ExplicitIcon.svelte';
	import { currentLocale, t } from '$lib/i18n.svelte';
	import { keyOf } from '$lib/shortcuts';
	import type { TrackSelection } from '$lib/selection.svelte';
	import { Checkbox } from './ui/checkbox';

	let {
		song,
		index,
		active = false,
		hideThumb = false,
		compact = false,
		showPlayCount = false,
		columns,
		hideRating = false,
		onplay,
		onAdd,
		onRemove,
		removeLabel = t('player.remove_from_playlist'),
		playlistId,
		queueIndex,
		inLibraryList = false,
		selection,
		selectionKey,
		lazy = false,
		trailing
	}: {
		song: SongItem;
		/** Position badge when set (playlist/queue); omitted for flat search results. */
		index?: number;
		active?: boolean;
		/** Hide the leading thumbnail (album track lists show a number, not a cover). */
		hideThumb?: boolean;
		/**
		 * Grid variant (home's Forgotten favourites): the duration joins the artist line instead of
		 * claiming its own column, and a like heart sits next to the ⋯ — narrow columns have no room
		 * for a separate duration column, and hearting is the whole point of that shelf.
		 */
		compact?: boolean;
		/**
		 * Opt-in, because `play_count` rides along on the song object wherever it goes after an album
		 * page (queue, previously played) and a narrow panel has no width to spare for it.
		 */
		showPlayCount?: boolean;
		/**
		 * The list's chosen columns (`TrackColumns.svelte`), on a playlist or album page under its
		 * column header. Set, the row takes the header's layout (`trackcolumns.ts`): it decides the
		 * plays, the duration and the added-by avatars too, and the explicit mark moves in front of
		 * the artist, as the header has no column for it.
		 */
		columns?: TrackColumn[];
		/**
		 * The narrow queue-panel variant: drops the inline thumbs and the explicit mark. Two buttons
		 * plus the duration leave nothing for the title and artists at that width, and the queue is
		 * not where you decide what to listen to. The ⋯ menu carries like and dislike either way.
		 */
		hideRating?: boolean;
		onplay: () => void;
		/** The row lives in Library ▸ Songs: passed through so its menu drops "Save to library". */
		inLibraryList?: boolean;
		/** Adds an "Add to playlist" menu item. */
		onAdd?: () => void;
		/** Adds a remove menu item (label via `removeLabel`). */
		onRemove?: () => void;
		removeLabel?: string;
		/** The playlist this row is playing from — adds "Remove from this playlist" to its menu. */
		playlistId?: string | null;
		/** This row's index in the backend queue, where it is one (the queue panel). */
		queueIndex?: number;
		/** Optional list-owned selection; the key identifies this occurrence, not the song. */
		selection?: TrackSelection;
		selectionKey?: string;
		/**
		 * For a list that mounts every row it has and grows without bound (Library ▸ Songs, Local
		 * music, History, all three paginated by an IntersectionObserver): lets the browser skip the
		 * rows that are off screen. Off by default because it is not free — see the comment on the
		 * row below.
		 */
		lazy?: boolean;
		/** Last in the row, after the ⋯ (the suggestions shelf's Add). Stop the click's propagation:
		 *  the row itself is a play button. */
		trailing?: Snippet;
	} = $props();
	const selectionDescriptionId = $props.id();
	// Queue rows only: a play record keeps the flag, and History has no use for it. Described on
	// the row, which is a button with its own label, so the mark's title alone is never read.
	const suggestedMark = $derived(!!song.suggested && queueIndex !== undefined);
	const suggestedId = `${selectionDescriptionId}-suggested`;

	// This row's cover, with the video's own frame behind it: a list can paint dozens of these at
	// once, and the art host is what fails on the networks in #729 (proxy, VPN, a CDN hiccup).
	// Two rungs, then the logo: the art the row came with, the frame, nothing.
	let coverStep = $state(0);
	$effect(() => {
		// Re-arm on the song under this row, which a queue reuses. The id is read too, since two
		// tracks can share one cover and the second must not open where the first failed.
		song.video_id;
		song.thumbnail;
		coverStep = 0;
	});
	const rungs = $derived(coverRungs(song.thumbnail, song.video_id, 96));
	const cover = $derived(rungs[coverStep]);

	// In a session as guest, clicking a song adds it to the shared queue instead of playing it —
	// reflect that in the hover icon + label so the row doesn't lie.
	const guestAdd = $derived(lt.role === 'guest');
	// A row for the track that is already playing is a pause button: playing it again would restart
	// it, and with crossfade on that is the song fading into itself (#920).
	const togglesPause = $derived(active && !guestAdd);
	// Only in select mode: at rest the row is a plain click-to-play row, with no checkbox and no
	// Space/click rebinding.
	const selectable = $derived(!!selection?.active && selectionKey !== undefined);
	const selected = $derived(selection?.has(selectionKey) ?? false);

	function togglePause() {
		api.togglePause().catch((e) => toast.error(String(e)));
	}

	// In select mode the row's menu acts on the whole selection when this row is in it; otherwise it
	// keeps adding just this row. While pages are still being fetched the floating bar disables its
	// button, so this says why instead of quietly adding the one row.
	const rowAdd = $derived(
		onAdd
			? () => {
					if (!(selectable && selected && selection!.count > 1)) onAdd();
					else if (selection!.pending || selection!.selectingAll)
						toast(
							selection!.pending
								? t('selection.pending', { count: selection!.pending })
								: t('common.loading')
						);
					else openAddManyToPlaylist([...selection!.songs]);
				}
			: undefined
	);

	function select(range = false) {
		if (selection && selectionKey !== undefined) selection.toggle(selectionKey, range);
	}

	function clickRow(e: MouseEvent) {
		// In select mode the row selects; Enter (onKey) is what still plays it.
		if (selectable) {
			e.preventDefault();
			select(e.shiftKey);
			return;
		}
		if (togglesPause) return togglePause();
		onplay();
	}

	// Digits and colons, nothing else. A queue saved before the parser stopped reading a name with a
	// colon in it ("Cast of EPIC: The Musical") as a length still holds those strings, and printing
	// one here squeezes the title and artists down to nothing.
	const duration = $derived(/^[\d:]+$/.test(song.duration ?? '') ? song.duration : undefined);

	const rated = $derived(ratingOf(song));
	// A local file has no YouTube identity, so there is nothing to rate (the same guard the ⋯ menu
	// applies to its like item). The compact variant has no room: it keeps its single heart.
	const showRating = $derived(!compact && !hideRating && !api.isLocalId(song.video_id));

	// Your own playlists holding this song, for the "saved" mark. Gated on `showRating` because it
	// answers the same three questions: a local file is in no YTM playlist, and the compact and
	// queue variants have no width left for another mark.
	const inPlaylists = $derived(showRating ? savedPlaylists(song.video_id) : []);

	// The whole row is a play target (role="button"), so mirror native button keyboard activation.
	// Only when the key lands on the row itself — keydowns bubble up from nested interactive
	// elements (⋯ menu, artist link), and hijacking those would play the row instead.
	function onKey(e: KeyboardEvent) {
		if (e.target !== e.currentTarget) {
			if (e.key === ' ') e.stopPropagation();
			return;
		}
		if (selection && selectable) {
			if ((e.ctrlKey || e.metaKey) && keyOf(e) === 'a') {
				e.preventDefault();
				e.stopPropagation();
				selection.selectAll();
				return;
			}
			if (e.key === 'Escape' || e.key === ' ') {
				e.preventDefault();
				e.stopPropagation();
				if (!e.repeat) {
					if (e.key === 'Escape') selection.exit();
					else select(e.shiftKey);
				}
				return;
			}
		}
		if (e.key === 'Enter' || e.key === ' ') {
			e.preventDefault();
			if (togglesPause) togglePause();
			else onplay();
		}
	}
</script>

<!-- Both rating buttons, so they can't drift apart. `icon` is a constant per call site, not a
     reactive ternary, which is the only way HugeiconsIcon takes it (it freezes at mount). -->
{#snippet rateButton(icon: IconSvgElement, want: 'like' | 'dislike', label: string)}
	<button
		class="cursor-pointer rounded-md p-1.5 text-muted-foreground hover:bg-accent/20 hover:text-foreground"
		aria-label={rated === want ? t('player.remove_rating') : label}
		aria-pressed={rated === want}
		onclick={(e) => {
			e.stopPropagation();
			toggleRating(song, want);
		}}
	>
		<!-- Liked wears the accent; disliked fills plain, since the accent reads as approval. -->
		<HugeiconsIcon
			{icon}
			class="h-4 w-4 {rated === want
				? `fill-current ${want === 'like' ? 'text-primary' : 'text-foreground'}`
				: ''}"
		/>
	</button>
{/snippet}

<!-- content-visibility, and only where `lazy` asks for it: a liked-songs list runs to thousands of
     rows and the browser keeps every one in style, layout and paint. 3.5rem is a row (8px padding,
     40px thumbnail, 8px); `auto` swaps in the measured size after first paint.

     It is not the free win it looks like, which is why it is opt-in now (issue #311). A row locking
     or unlocking changes the paint artifact, so on a list where rows cross the boundary on every
     frame the browser re-composites the whole region rather than sliding a layer. Measured in
     Chromium at 6x CPU throttling (`ui/perf/scroll.mjs`), frames over 20 ms across a wheel gesture:
     the queue panel pays 28% for it and 7% without, while Library ▸ Songs at 400 rows pays 8% with
     it and 29% without. The queue and the playlist page window their rows themselves
     (`rows.svelte.ts`), so they have nothing left for it to skip; the three paginated lists do.

     No `transition-colors`, and the hover-only controls below hide with `invisible`, not `opacity-0`
     (issue #311). Scrolling drags the whole list under a stationary pointer, so every row that goes
     past takes :hover and drops it again — with a transition that is a 150 ms repaint per row with
     several always in flight, and `opacity` below 1 puts an effect node in the paint property tree
     for every row, which Chromium re-walks on every frame it composites. Measured in Chromium at 4x
     CPU throttling (`ui/perf/scroll.mjs`), frames over 20 ms across a wheel gesture: queue panel
     50% -> 6%, Library > Songs 14% -> 1%. Hover still lands, it just lands at once. -->
<div
	role="button"
	tabindex="0"
	data-ctx
	onclick={clickRow}
	onkeydown={onKey}
	data-selection-key={selectionKey}
	data-selected={selectable ? selected : undefined}
	aria-describedby={[selectable && selectionDescriptionId, suggestedMark && suggestedId]
		.filter(Boolean)
		.join(' ') || undefined}
	aria-label={selectable ? t(guestAdd ? 'selection.track_guest' : 'selection.track', { title: song.title }) : togglesPause ? `${playback.paused ? 'Play' : 'Pause'} ${song.title}` : guestAdd ? `Add ${song.title} to the session queue` : `Play ${song.title}`}
	class="group flex w-full cursor-pointer items-center gap-3 rounded-lg p-2 hover:bg-accent/10 {selected
		? 'bg-primary/15'
		: active
		? 'bg-accent/10'
		: ''} {lazy && !compact ? '[content-visibility:auto] [contain-intrinsic-size:auto_3.5rem]' : ''}"
>
	{#if selectable}
		<span id={selectionDescriptionId} class="sr-only">
			{t(selected ? 'selection.selected' : 'selection.not_selected')}
		</span>
		<Checkbox
			checked={selected}
			aria-label={t('selection.select_track', { title: song.title })}
			class="cursor-pointer"
			onclick={(e) => {
				// The list owns checked state, including Shift ranges whose endpoint stays selected.
				e.preventDefault();
				e.stopPropagation();
				select(e.shiftKey);
			}}
			onkeydown={(e) => {
				if (e.key === ' ') {
					e.preventDefault(); e.stopPropagation();
					if (!e.repeat) select(e.shiftKey);
				}
				if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); selection!.exit(); }
				if ((e.ctrlKey || e.metaKey) && keyOf(e) === 'a') {
					e.preventDefault(); e.stopPropagation(); selection!.selectAll();
				}
			}}
		/>
	{/if}
	<div class="flex min-w-0 items-center gap-3 {columns ? TITLE : 'flex-1'}">
		<div class="flex min-w-0 shrink-0 items-center gap-3">
			{#if index !== undefined}
				<span
					class="relative w-5 shrink-0 text-center text-xs {active
						? 'text-primary'
						: 'text-muted-foreground'}"
				>
					<!-- Kept in flow on the playing row too, invisible: it is what sizes the column. -->
					<span class={active ? 'invisible' : selectable ? '' : 'group-hover:invisible'}>
						{index + 1}
					</span>
					{#if active}
						<!-- The playing row's mark in place of its number. Still, on purpose: anything that
						     loops keeps the compositor from ever idling while a track plays. -->
						<HugeiconsIcon
							icon={VolumeHighIcon}
							class="absolute inset-0 m-auto h-3.5 w-3.5 {selectable ? '' : 'group-hover:invisible'}"
						/>
					{/if}
					{#if togglesPause}
						<!-- Same slot, but a pause mark: this row pauses the track instead of restarting it. -->
						<HugeiconsIcon
							icon={PauseIcon}
							altIcon={PlayIcon}
							showAlt={playback.paused}
							class="invisible absolute inset-0 m-auto h-3.5 w-3.5 {selectable ? '' : 'group-hover:visible'}"
						/>
					{:else}
						<HugeiconsIcon
							icon={guestAdd ? PlayListAddIcon : PlayIcon}
							class="invisible absolute inset-0 m-auto h-3.5 w-3.5 {selectable ? '' : 'group-hover:visible'}"
						/>
					{/if}
				</span>
			{/if}
			{#if !hideThumb}
				{#if cover}
					<img
						src={cover}
						alt=""
						onerror={() => (coverStep = nextRung(coverStep))}
						onload={(e) => isMissingThumb(e) && (coverStep = nextRung(coverStep))}
						class="h-10 w-10 shrink-0 rounded-md object-cover"
						loading="lazy"
					/>
				{:else}
					<!-- An untagged file has no artwork of its own. The logo keeps the row aligned with
					     its neighbours. -->
					<div
						class="flex h-10 w-10 shrink-0 items-center justify-center rounded-md bg-muted text-muted-foreground/20"
					>
						<LogoMark class="size-3/4" />
					</div>
				{/if}
			{/if}
		</div>
		<div class="min-w-0 flex-1">
			<div class="flex min-w-0 items-center gap-2">
				<span class="min-w-0 truncate text-sm font-medium {active ? 'text-primary' : ''}">
					{song.title}
				</span>
				{#if song.queued_by}
					<span
						class="shrink-0 rounded-full bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium text-primary"
					>
						{song.queued_by}
					</span>
				{/if}
			</div>
			<div class="flex min-w-0 items-center gap-1 text-xs text-muted-foreground">
				{#if columns && song.explicit}
					<ExplicitIcon class="mr-0.5 h-3.5 w-3.5 shrink-0" />
				{/if}
				<!-- In front of the artist, where the explicit mark goes: it says where the track came
				     from, and the title keeps its whole width to truncate in. -->
				{#if suggestedMark}
					<span class="mr-0.5 shrink-0 text-primary" title={t('player.suggested')}>
						<HugeiconsIcon icon={SuggestedIcon} class="h-3 w-3" />
						<span id={suggestedId} class="sr-only">{t('player.suggested')}</span>
					</span>
				{/if}
				<ArtistLine runs={song.artist_runs} text={song.artists} />
				{#if compact && duration}
					<!-- No leading dot with nothing before it: a search row can come back artist-less
					     (YouTube drops the name when the query is the artist), leaving the length alone
					     on the line. -->
					<span class="shrink-0">{song.artists.trim() ? '· ' : ''}{duration}</span>
				{/if}
			</div>
		</div>
	</div>

	<!-- Album rows only. Wide rows are mostly empty between the title and the duration, so it takes a
	     centred column of its own there; narrow ones sit it next to the duration at its natural width
	     rather than dropping it, since it never needs more than "1,234 plays" worth of room. -->
	{#if song.play_count && showPlayCount && !compact && !columns}
		<div class="flex shrink-0 items-center justify-center text-xs text-muted-foreground lg:flex-1">
			<span class="truncate">{t('library.play_count', { count: song.play_count })}</span>
		</div>
	{/if}

	{#snippet avatars()}
		<div class="flex shrink-0 -space-x-1.5" title={t('library.added_by', { user: song.added_by ?? '' })}>
			{#each song.added_by_avatars ?? [] as src, i (i)}
				{#if i < 3}
					<img
						{src}
						alt=""
						class="h-5 w-5 shrink-0 rounded-full object-cover ring-2 ring-background"
						loading="lazy"
					/>
				{/if}
			{/each}
		</div>
	{/snippet}

	{#if columns}
		<!-- One cell per column, drawn on every row whether it has a value or not, so none can pull
		     its neighbours out from under their labels. Widths and breakpoints: `CELL`. -->
		{#each columns as c (c)}
			{#if c === 'album'}
				<span class="truncate text-xs text-muted-foreground {CELL.album}">
					{#if song.album_id}
						<button
							class="block max-w-full cursor-pointer truncate text-left hover:text-foreground hover:underline"
							onclick={(e) => {
								e.stopPropagation();
								goto(`/album/${encodeURIComponent(song.album_id!)}`);
							}}
						>
							{song.album}
						</button>
					{:else}
						{song.album ?? ''}
					{/if}
				</span>
			{:else if c === 'added'}
				<span
					class="truncate text-xs text-muted-foreground {CELL.added}"
					title={song.added_at ? addedTitle(song.added_at, tagOf(currentLocale.id)) : undefined}
				>
					{song.added_at ? addedLabel(song.added_at, tagOf(currentLocale.id)) : ''}
				</span>
			{:else if c === 'by'}
				<span class={CELL.by}>
					{#if song.added_by_avatars?.length}{@render avatars()}{/if}
				</span>
			{:else if c === 'plays'}
				<span class="truncate text-xs tabular-nums text-muted-foreground {CELL.plays}">
					{song.play_count ?? ''}
				</span>
			{:else if c === 'mine'}
				<!-- Blank, not 0: on a list you're still getting to know, the few you have played
				     should stand out. -->
				<span class="truncate text-xs tabular-nums text-muted-foreground {CELL.mine}">
					{myPlays.counts[song.video_id] || ''}
				</span>
			{/if}
		{/each}
	{/if}

	<div class="flex shrink-0 items-center {compact ? 'gap-0.5' : 'gap-2'} {columns ? END : ''}">
		<!-- Collaborative playlists only: who put this track in the list. Every row on such a page
		     carries one, so it can't leave a hole on its neighbours. A Taste Match row that several
		     members share overlaps their avatars, growing leftward so the marks stay in column.
		     Under a column header it is a column of its own (Added by) instead. -->
		{#if song.added_by_avatars?.length && !compact && !columns}
			{@render avatars()}
		{/if}
		<!-- Both marks are always on, unlike the thumbs beside them: they are properties of the song,
		     not actions, so hiding either until the pointer arrives would hide half of what it's for.
		     Each also keeps its slot when it has nothing to show, or a track without an explicit tag
		     would pull its checkmark into the tag's place and the column would zig-zag down the list.
		     The checkmark's slot only exists once something is indexed: signed out, or before the
		     first crawl, reserving it would be a hole on every row that can never fill. -->
		{#snippet saved()}
			{#if showRating && anySaved()}
				<span class="flex h-7 w-7 shrink-0 items-center justify-center">
					{#if inPlaylists.length}
						<SavedInPlaylists playlists={inPlaylists} />
					{/if}
				</span>
			{/if}
		{/snippet}
		{#if !columns}{@render saved()}{/if}
		{#if !hideRating && !columns}
			<span class="flex h-3.5 w-3.5 shrink-0 items-center">
				{#if song.explicit}
					<ExplicitIcon class="h-3.5 w-3.5 text-muted-foreground" />
				{/if}
			</span>
		{/if}
		{#if showRating}
			<!-- Hover-revealed, except on a row that carries a rating: at rest that filled thumb is the
			     only place the state shows at all. Hidden rather than removed, so the duration and the ⋯
			     don't shift sideways when the pointer arrives. `group-focus-within`, not the button's own
			     `focus-within`: a hidden element can't take focus, so the row (which is focusable) is
			     what has to reveal it before Tab can reach it. -->
			<div
				class="flex items-center gap-0.5 {rated === 'indifferent'
					? 'invisible group-focus-within:visible group-hover:visible'
					: ''}"
			>
				{@render rateButton(ThumbsUpIcon, 'like', t('common.like'))}
				{@render rateButton(ThumbsDownIcon, 'dislike', t('common.dislike'))}
			</div>
		{/if}
		<!-- Under a column header the checkmark sits by the duration, the thumbs that only show on
		     hover to its left: at rest the row ends "✓ 3:06" instead of a mark, a gap, then the length. -->
		{#if columns}{@render saved()}{/if}
		{#if !compact && (columns ? columns.includes('duration') : true)}
			<!-- A fixed slot, or every mark to its left moves with the digits (#463). `tabular-nums`
			     alone isn't enough: DM Sans has no tabular figures, and 10:00 is wider in any font.
			     5ch holds up to 59:59; an hour-long track still widens its own row. The slot stays
			     empty for a row whose stored length didn't survive (a listen recorded without one,
			     #911), or the row ends a few pixels over from its neighbours. -->
			<span class="min-w-[5ch] shrink-0 text-right text-xs tabular-nums text-muted-foreground">{duration ?? ''}</span>
		{/if}
		{#if compact}
			<!-- Persistent, not hover-only: a filled heart is state the row has to keep showing. -->
			<button
				class="cursor-pointer rounded-md p-1.5 text-muted-foreground hover:bg-accent/20 hover:text-foreground"
				aria-label={isLiked(song) ? t('player.remove_from_liked') : t('player.save_to_liked')}
				aria-pressed={isLiked(song)}
				onclick={(e) => {
					e.stopPropagation();
					toggleRating(song, 'like');
				}}
			>
				<HugeiconsIcon
					icon={FavouriteIcon}
					class="h-4 w-4 {isLiked(song) ? 'fill-current text-primary' : ''}"
				/>
			</button>
		{/if}
		<TrackMenu
			{song}
			onAdd={rowAdd}
			{onRemove}
			{removeLabel}
			{playlistId}
			{queueIndex}
			{inLibraryList}
			triggerClass="cursor-pointer rounded-md p-1.5 text-muted-foreground hover:bg-accent/20 hover:text-foreground {compact
				? ''
				: 'invisible group-focus-within:visible group-hover:visible'}"
		/>
		{@render trailing?.()}
	</div>
</div>

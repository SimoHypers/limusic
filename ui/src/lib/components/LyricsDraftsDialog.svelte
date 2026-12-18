<script lang="ts">
	import { untrack } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import {
		ArrowLeft01Icon,
		ArrowRight01Icon,
		Delete02Icon,
		MusicNote01Icon
	} from '@hugeicons/core-free-icons';
	import { Button } from '$lib/components/ui/button';
	import * as AlertDialog from '$lib/components/ui/alert-dialog';
	import * as Dialog from '$lib/components/ui/dialog';
	import * as api from '$lib/api';
	import { draftKey, listDrafts, type DraftSummary } from '$lib/lyricsedit';
	import { limusic } from '$lib/limusic.svelte';
	import { playback, toast, ui } from '$lib/player.svelte';
	import { thumb } from '$lib/thumb';
	import { t } from '$lib/i18n.svelte';

	const PAGE_SIZE = 5;

	let {
		open = $bindable(false),
		onchange,
		onclose
	}: {
		open: boolean;
		onchange?: () => void;
		onclose?: (openedEditor: boolean) => void;
	} = $props();

	let drafts = $state<DraftSummary[]>([]);
	let resolved = $state<Record<string, api.SongItem>>({});
	let openingId = $state<string | null>(null);
	let confirmDelete = $state<DraftSummary | null>(null);
	let pageIndex = $state(0);
	let loadSeq = 0;
	let wasOpen = false;

	const totalPages = $derived(Math.max(1, Math.ceil(drafts.length / PAGE_SIZE)));
	const pageDrafts = $derived(
		drafts.slice(pageIndex * PAGE_SIZE, (pageIndex + 1) * PAGE_SIZE)
	);

	/** "3:21" / "1:02:03" in seconds. */
	function clockSecs(d?: string): number {
		const parts = (d ?? '').split(':').map(Number);
		return parts.length && !parts.some(Number.isNaN) ? parts.reduce((a, b) => a * 60 + b, 0) : 0;
	}

	function storageEntries(): [string, string | null][] {
		try {
			const entries: [string, string | null][] = [];
			for (let i = 0; i < localStorage.length; i++) {
				const k = localStorage.key(i);
				if (k) entries.push([k, localStorage.getItem(k)]);
			}
			return entries;
		} catch {
			return [];
		}
	}

	function hydrateVisiblePage() {
		const seq = ++loadSeq;
		const missingMeta = pageDrafts.filter(
			(d) => (!d.title || !d.thumbnail) && !untrack(() => resolved[d.videoId])
		);
		for (const d of missingMeta) {
			api.song(d.videoId)
				.then((song) => {
					if (seq !== loadSeq) return;
					resolved = { ...resolved, [d.videoId]: song };
				})
				.catch(() => {});
		}
	}

	function refreshDrafts() {
		const list = listDrafts(storageEntries());
		drafts = list;
		pageIndex = Math.min(pageIndex, Math.max(0, Math.ceil(list.length / PAGE_SIZE) - 1));
	}

	$effect(() => {
		if (open) {
			untrack(() => {
				if (!wasOpen) {
					wasOpen = true;
					pageIndex = 0;
				}
				refreshDrafts();
			});
		} else {
			wasOpen = false;
			confirmDelete = null;
		}
	});

	$effect(() => {
		if (open && confirmDelete === null) {
			void pageDrafts;
			untrack(hydrateVisiblePage);
		}
	});

	function displayTitle(d: DraftSummary): string {
		return d.title ?? resolved[d.videoId]?.title ?? d.videoId;
	}

	function displayArtists(d: DraftSummary): string {
		return d.artists ?? resolved[d.videoId]?.artists ?? '';
	}

	function displayThumb(d: DraftSummary): string | undefined {
		return thumb(d.thumbnail ?? resolved[d.videoId]?.thumbnail, 120);
	}

	async function openDraft(d: DraftSummary) {
		if (openingId) return;
		openingId = d.videoId;
		try {
			const cached = resolved[d.videoId];
			const fetched = cached ?? (await api.song(d.videoId).catch(() => null));
			if (fetched && !resolved[d.videoId]) {
				resolved = { ...resolved, [d.videoId]: fetched };
			}
			const song: api.SongItem = fetched ?? {
				video_id: d.videoId,
				title: d.title ?? d.videoId,
				artists: d.artists ?? '',
				thumbnail: d.thumbnail
			};
			if (playback.now?.videoId !== d.videoId) {
				api.play(song).catch(() => {});
			}
			limusic.fixing = null;
			limusic.openingDraft = {
				videoId: d.videoId,
				title: song.title || d.title || d.videoId,
				artists: song.artists || d.artists || '',
				thumbnail: song.thumbnail ?? d.thumbnail,
				duration: clockSecs(song.duration) || undefined
			};
			if (onclose) {
				onclose(true);
			} else {
				open = false;
				ui.settingsOpen = false;
			}
			if (page.url.pathname === '/lyrics-editor') ui.epoch += 1;
			else goto('/lyrics-editor');
		} finally {
			openingId = null;
		}
	}

	function deleteConfirmed() {
		const target = confirmDelete;
		if (!target) return;
		try {
			localStorage.removeItem(draftKey(target.videoId));
		} catch (e) {
			confirmDelete = null;
			toast.error(String(e));
			return;
		}
		limusic.deletedDraft = {
			videoId: target.videoId,
			epoch: limusic.deletedDraft.epoch + 1
		};
		confirmDelete = null;
		refreshDrafts();
		onchange?.();
		toast.success(t('toasts.draft_deleted'));
	}
</script>

<Dialog.Root
	open={open && confirmDelete === null}
	onOpenChange={(v) => {
		if (!v && confirmDelete === null && !openingId) {
			open = false;
			onclose?.(false);
		}
	}}
>
	<Dialog.Content class="sm:max-w-lg">
		<Dialog.Header>
			<Dialog.Title>{t('limusic.drafts.title')}</Dialog.Title>
			<Dialog.Description>{t('limusic.drafts.hint')}</Dialog.Description>
		</Dialog.Header>

		{#if drafts.length === 0}
			<div class="rounded-xl border border-border/60 bg-muted/40 px-4 py-6 text-center">
				<p class="text-sm font-medium">{t('limusic.drafts.empty')}</p>
				<p class="mt-1 text-xs text-muted-foreground">{t('limusic.drafts.empty_hint')}</p>
			</div>
		{:else}
			<div class="max-h-[60vh] divide-y divide-border/60 overflow-y-auto rounded-xl border">
				{#each pageDrafts as d (d.videoId)}
					{@const art = displayThumb(d)}
					{@const artistText = displayArtists(d)}
					{@const progress = t('limusic.drafts.progress', {
						timed: String(d.timedLines),
						total: String(d.totalLines)
					})}
					<div class="flex items-center justify-between gap-3 px-4 py-3">
						<div class="flex min-w-0 flex-1 items-center gap-3">
							<div class="flex size-10 shrink-0 items-center justify-center overflow-hidden rounded-lg bg-muted">
								{#if art}
									<img src={art} alt="" class="h-full w-full object-cover" />
								{:else}
									<HugeiconsIcon icon={MusicNote01Icon} class="size-[18px] text-muted-foreground" />
								{/if}
							</div>
							<div class="min-w-0 flex-1">
								<p class="truncate text-sm font-medium">{displayTitle(d)}</p>
								<p class="truncate text-xs text-muted-foreground">
									{[artistText, progress].filter(Boolean).join(' • ')}
								</p>
							</div>
						</div>
						<div class="flex shrink-0 items-center gap-1.5">
							<!-- Status hues, not theme tokens: green is lyrics already approved, blue is new ones. -->
							<span
								class="mr-1.5 shrink-0 rounded-full px-2 py-0.5 text-[10px] font-medium {d.improving
									? 'bg-emerald-500/15 text-emerald-500'
									: 'bg-sky-500/15 text-sky-500'}"
							>
								{d.improving ? t('limusic.drafts.editing_published') : t('limusic.drafts.new')}
							</span>
							<Button
								variant="outline"
								size="sm"
								disabled={openingId !== null}
								onclick={() => openDraft(d)}
							>
								{openingId === d.videoId
									? t('limusic.drafts.opening')
									: t('limusic.drafts.open')}
							</Button>
							<Button
								variant="ghost"
								size="icon-sm"
								class="text-muted-foreground hover:text-destructive"
								aria-label={t('common.delete')}
								disabled={openingId !== null}
								onclick={() => (confirmDelete = d)}
							>
								<HugeiconsIcon icon={Delete02Icon} class="size-4" />
							</Button>
						</div>
					</div>
				{/each}
			</div>

			{#if totalPages > 1}
				<div class="flex items-center justify-between pt-1">
					<Button
						variant="outline"
						size="icon-sm"
						aria-label={t('limusic.drafts.prev_page')}
						disabled={pageIndex === 0}
						onclick={() => (pageIndex = Math.max(0, pageIndex - 1))}
					>
						<HugeiconsIcon icon={ArrowLeft01Icon} class="size-4" />
					</Button>
					<span class="text-xs text-muted-foreground tabular-nums">
						{t('limusic.drafts.page', {
							page: String(pageIndex + 1),
							total: String(totalPages)
						})}
					</span>
					<Button
						variant="outline"
						size="icon-sm"
						aria-label={t('limusic.drafts.next_page')}
						disabled={pageIndex >= totalPages - 1}
						onclick={() => (pageIndex = Math.min(totalPages - 1, pageIndex + 1))}
					>
						<HugeiconsIcon icon={ArrowRight01Icon} class="size-4" />
					</Button>
				</div>
			{/if}
		{/if}
	</Dialog.Content>
</Dialog.Root>

<AlertDialog.Root
	open={confirmDelete !== null}
	onOpenChange={(v) => {
		if (!v) confirmDelete = null;
	}}
>
	<AlertDialog.Content>
		<AlertDialog.Header>
			<AlertDialog.Media class="bg-destructive/10 text-destructive">
				<HugeiconsIcon icon={Delete02Icon} />
			</AlertDialog.Media>
			<AlertDialog.Title>{t('limusic.drafts.delete_title')}</AlertDialog.Title>
			<AlertDialog.Description>
				{confirmDelete
					? t('limusic.drafts.delete_desc', { title: displayTitle(confirmDelete) })
					: ''}
			</AlertDialog.Description>
		</AlertDialog.Header>
		<AlertDialog.Footer>
			<AlertDialog.Cancel>{t('common.cancel')}</AlertDialog.Cancel>
			<AlertDialog.Action variant="destructive" onclick={deleteConfirmed}>
				{t('limusic.drafts.delete_confirm')}
			</AlertDialog.Action>
		</AlertDialog.Footer>
	</AlertDialog.Content>
</AlertDialog.Root>

<script lang="ts">
	// "Open link": paste a YouTube Music URL and land on the item (#63). The way into a playlist
	// that is shared by link only, so it never turns up in search or the library.
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { Link04Icon } from '@hugeicons/core-free-icons';
	import * as Dialog from '$lib/components/ui/dialog';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import {
		getPlaylist,
		INVITE_INVALID,
		joinPlaylistCollaboration,
		onOpenLink,
		takeLaunchArgs,
		type PlaylistPage
	} from '$lib/api';
	import { hrefFor } from '$lib/browse';
	import { parseYtLink, type LinkTarget } from '$lib/ytlink';
	import { invalidateCachedPrefix } from '$lib/pagecache';
	import { thumb } from '$lib/thumb';
	import { auth, loadLibrary, startRadio, toast, ui } from '$lib/player.svelte';
	import { t } from '$lib/i18n.svelte';
	import { isSpotifyLink, openSpotifyLink } from '$lib/import.svelte';

	let url = $state('');

	type CollabInvite = { id: string; token: string };
	let invite = $state<CollabInvite | null>(null);
	let preview = $state<PlaylistPage | null>(null);
	let previewLoading = $state(false);
	let joining = $state(false);
	let previewSeq = 0;
	let joinSeq = 0;

	const previewArtwork = $derived(thumb(preview?.cover ?? preview?.thumbnail, 200));

	function closeInvite() {
		previewSeq += 1;
		joinSeq += 1;
		invite = null;
		preview = null;
		previewLoading = false;
		joining = false;
	}

	async function openInvite(id: string, token: string) {
		if (joining) return;
		const seq = ++previewSeq;
		joinSeq += 1;
		invite = { id, token };
		preview = null;
		previewLoading = true;
		joining = false;
		try {
			const page = await getPlaylist(id);
			if (seq !== previewSeq) return;
			preview = page;
		} catch {
			// Still allow joining or opening the playlist with the fallback title.
		} finally {
			if (seq === previewSeq) previewLoading = false;
		}
	}

	function viewInvitePlaylist() {
		if (!invite || joining) return;
		const dest = hrefFor({ kind: 'playlist', id: invite.id, title: preview?.title ?? '' });
		closeInvite();
		goto(dest);
	}

	async function confirmJoin() {
		if (!invite || joining || !auth.account?.signedIn) return;
		const { id, token } = invite;
		const title = preview?.title ?? '';
		const op = ++joinSeq;
		joining = true;
		try {
			const joined = await joinPlaylistCollaboration(id, token);
			invalidateCachedPrefix(`playlist:${id}`);
			void loadLibrary(true);
			if (op !== joinSeq) return;
			// Already in is no failure: the playlist opens all the same.
			if (joined) toast.success(t('toasts.collab_joined'));
			else toast(t('toasts.collab_already_joined'));
			closeInvite();
			goto(hrefFor({ kind: 'playlist', id, title }));
		} catch (e) {
			if (op === joinSeq)
				toast.error(e === INVITE_INVALID ? t('toasts.collab_invite_invalid') : String(e));
		} finally {
			if (op === joinSeq) joining = false;
		}
	}

	// A song has no page to open, so it plays, with its radio behind it like every other song
	// you click. The link carries the id and nothing else, so the title comes from YouTube.
	function open(target: LinkTarget) {
		if (target.kind === 'playlist' && target.collabToken) {
			void openInvite(target.id, target.collabToken);
			return;
		}
		if (target.kind === 'song') startRadio('song', target.id, undefined, target.start);
		else goto(hrefFor({ ...target, title: '' }));
	}

	function submit(e: Event) {
		e.preventDefault();
		// A Spotify link opens its YouTube Music counterpart, or the import for a playlist (#375).
		if (isSpotifyLink(url)) {
			ui.linkOpen = false;
			openSpotifyLink(url.trim());
			url = '';
			return;
		}
		const target = parseYtLink(url);
		if (!target) {
			toast.error(t('dialogs.link.invalid_link'));
			return;
		}
		ui.linkOpen = false;
		url = '';
		open(target);
	}

	// The same from outside the app (#348): `limusic-app <link>`, from Rust at launch or from a
	// second launch while this one runs. Flags ride along in argv (`--autostart`, macOS's `-psn_`),
	// and a leading word like `open` is skipped too, since the first argument that parses wins.
	onMount(() => {
		const fromArgs = (args: string[]) => {
			const given = args.filter((a) => !a.startsWith('-'));
			if (!given.length) return;
			const spotify = given.find(isSpotifyLink);
			if (spotify) return openSpotifyLink(spotify);
			const target = given.map(parseYtLink).find((x) => x);
			if (target) open(target);
			else toast.error(t('dialogs.link.invalid_link'));
		};
		const un = onOpenLink(fromArgs);
		takeLaunchArgs()
			.then(fromArgs)
			.catch(() => {});
		return () => un.then((u) => u());
	});
</script>

<Dialog.Root bind:open={ui.linkOpen}>
	<Dialog.Content class="sm:max-w-md">
		<Dialog.Header>
			<Dialog.Title>{t('dialogs.link.title')}</Dialog.Title>
			<Dialog.Description>
				{t('dialogs.link.desc')}
			</Dialog.Description>
		</Dialog.Header>
		<form class="flex gap-2" onsubmit={submit}>
			<Input bind:value={url} placeholder="https://music.youtube.com/playlist?list=..." />
			<Button type="submit" disabled={!url.trim()}>{t('dialogs.link.open')}</Button>
		</form>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root
	open={invite !== null}
	onOpenChange={(o) => {
		if (!o && !joining) closeInvite();
	}}
>
	<Dialog.Content
		class="sm:max-w-md"
		showCloseButton={!joining}
		onInteractOutside={(e) => {
			if (joining) e.preventDefault();
		}}
		onEscapeKeydown={(e) => {
			if (joining) e.preventDefault();
		}}
	>
		<Dialog.Header>
			<Dialog.Title>{t('dialogs.collab_invite.title')}</Dialog.Title>
			<Dialog.Description>
				{t('dialogs.collab_invite.desc')}
			</Dialog.Description>
		</Dialog.Header>

		<div class="flex items-center gap-3 rounded-xl border border-border/60 bg-muted/40 p-3">
			<div class="flex h-14 w-14 shrink-0 items-center justify-center overflow-hidden rounded-lg bg-muted">
				{#if previewArtwork}
					<img src={previewArtwork} alt="" class="h-full w-full object-cover" />
				{:else}
					<HugeiconsIcon icon={Link04Icon} class="h-6 w-6 text-muted-foreground" />
				{/if}
			</div>
			<div class="min-w-0 flex-1 space-y-1">
				<div class="flex items-center gap-1.5">
					<span
						class="rounded-full bg-primary/15 px-2 py-0.5 text-[10px] font-medium uppercase tracking-wide text-primary"
					>
						{t('library.collab')}
					</span>
				</div>
				<p class="truncate text-sm font-semibold {previewLoading ? 'animate-pulse text-muted-foreground' : ''}">
					{preview?.title || t('dialogs.collab_invite.fallback_title')}
				</p>
				{#if previewLoading}
					<p class="truncate text-xs text-muted-foreground">{t('dialogs.collab_invite.loading')}</p>
				{:else if preview?.subtitle}
					<p class="truncate text-xs text-muted-foreground">{preview.subtitle}</p>
				{/if}
			</div>
		</div>

		{#if !auth.account?.signedIn}
			<p class="text-xs text-muted-foreground">{t('dialogs.collab_invite.sign_in_required')}</p>
		{/if}

		<Dialog.Footer class="gap-2 sm:gap-2">
			<Button variant="ghost" disabled={joining} onclick={closeInvite}>
				{t('common.cancel')}
			</Button>
			<Button variant="outline" disabled={joining} onclick={viewInvitePlaylist}>
				{t('dialogs.collab_invite.view_only')}
			</Button>
			<Button disabled={joining || !auth.account?.signedIn} onclick={confirmJoin}>
				{joining ? t('dialogs.collab_invite.joining') : t('dialogs.collab_invite.join')}
			</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>

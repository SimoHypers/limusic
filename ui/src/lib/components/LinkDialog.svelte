<script lang="ts">
	// "Open link": paste a YouTube Music URL and land on the item (#63). The way into a playlist
	// that is shared by link only, so it never turns up in search or the library.
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import {
		Loading03Icon,
		PlaylistIcon,
		UserAdd01Icon,
		UserGroupIcon,
		ViewIcon
	} from '@hugeicons/core-free-icons';
	import * as Dialog from '$lib/components/ui/dialog';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import {
		getPlaylist,
		INVITE_INVALID,
		joinPlaylistCollaboration,
		ltGetState,
		ltJoinRoom,
		ltSetServerUrl,
		onOpenLink,
		takeLaunchArgs,
		type PlaylistPage
	} from '$lib/api';
	import { hrefFor } from '$lib/browse';
	import { makeInvite, parseInviteLink } from '$lib/invite';
	import { applyLtState, lt } from '$lib/lt.svelte';
	import { parseYtLink, type LinkTarget } from '$lib/ytlink';
	import { invalidateCachedPrefix } from '$lib/pagecache';
	import { thumb } from '$lib/thumb';
	import { auth, library, loadLibrary, startRadio, toast, ui } from '$lib/player.svelte';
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
			if (joined) {
				invalidateCachedPrefix(`playlist:${id}`);
				void loadLibrary(true);
			}
			if (op !== joinSeq) return;
			if (joined) toast.success(t('toasts.collab_joined'));
			else {
				// YouTube refused it the way it refuses a collaborator already in, but also an old
				// link to a playlist others have joined. Joining saves it to the library, so the
				// library tells which.
				const bare = id.replace(/^VL/, '');
				if (!library.items.some((i) => i.id.replace(/^VL/, '') === bare)) {
					toast.error(t('toasts.collab_invite_invalid'));
					return;
				}
				toast(t('toasts.collab_already_joined'));
			}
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

	async function openListenInvite(invite: { server: string; code: string }) {
		if (!lt.defaultServerUrl) {
			await ltGetState().then(applyLtState).catch(() => {});
		}
		if (lt.role !== 'none' || lt.requesting) {
			ui.ltOpen = true;
			if (lt.roomCode?.toUpperCase() !== invite.code) {
				toast.error(t('dialogs.listen_together.err_already_in_room'));
			}
			return;
		}
		const server = invite.server && invite.server !== lt.defaultServerUrl ? invite.server : '';
		ui.ltPendingInvite = makeInvite(server, invite.code);
		ui.ltOpen = true;
		const savedName = (localStorage.getItem('lt_name') ?? '').trim();
		if (!savedName) return;
		try {
			if (server !== lt.serverUrl) await ltSetServerUrl(server);
			await ltJoinRoom(invite.code, savedName);
		} catch (e) {
			toast.error(String(e));
		}
	}

	function submit(e: Event) {
		e.preventDefault();
		const invite = parseInviteLink(url);
		if (invite) {
			ui.linkOpen = false;
			url = '';
			void openListenInvite(invite);
			return;
		}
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
			const invite = given.map(parseInviteLink).find((x) => x);
			if (invite) return void openListenInvite(invite);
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
		showCloseButton={!joining}
		onInteractOutside={(e) => {
			if (joining) e.preventDefault();
		}}
		onEscapeKeydown={(e) => {
			if (joining) e.preventDefault();
		}}
	>
		<div class="flex flex-col items-center gap-4 pt-2 text-center">
			<!-- The badge says what kind of invite this is, so the title can be the playlist. -->
			<div class="relative">
				<div class="flex h-32 w-32 items-center justify-center overflow-hidden rounded-2xl bg-muted">
					{#if previewArtwork}
						<img src={previewArtwork} alt="" class="h-full w-full object-cover" />
					{:else}
						<HugeiconsIcon icon={PlaylistIcon} class="h-10 w-10 text-muted-foreground" />
					{/if}
				</div>
				<span
					class="absolute -right-2 -bottom-2 flex h-9 w-9 items-center justify-center rounded-full bg-primary text-primary-foreground ring-4 ring-background"
				>
					<HugeiconsIcon icon={UserGroupIcon} class="h-4.5 w-4.5" />
				</span>
			</div>
			<Dialog.Header class="w-full items-center gap-1.5">
				<Dialog.Title class="line-clamp-2 text-lg leading-snug">
					{preview?.title || t('dialogs.collab_invite.fallback_title')}
				</Dialog.Title>
				<p class="w-full truncate text-xs text-muted-foreground">
					{previewLoading ? t('dialogs.collab_invite.loading') : (preview?.subtitle ?? '')}
				</p>
				<Dialog.Description class="pt-1.5">{t('dialogs.collab_invite.desc')}</Dialog.Description>
			</Dialog.Header>
			{#if !auth.account?.signedIn}
				<p class="text-xs text-muted-foreground">{t('dialogs.collab_invite.sign_in_required')}</p>
			{/if}
		</div>

		<!-- View keeps its own width and Join takes the rest: Join's label is the long one, and in some
		     languages longer still, so it truncates inside the button rather than spill out of it. -->
		<div class="flex gap-2">
			<Button variant="outline" class="gap-1.5" disabled={joining} onclick={viewInvitePlaylist}>
				<HugeiconsIcon icon={ViewIcon} class="h-4 w-4" />
				{t('dialogs.collab_invite.view_only')}
			</Button>
			<Button
				class="min-w-0 flex-1 shrink gap-1.5"
				disabled={joining || !auth.account?.signedIn}
				onclick={confirmJoin}
			>
				<HugeiconsIcon
					icon={joining ? Loading03Icon : UserAdd01Icon}
					class="h-4 w-4 {joining ? 'animate-spin' : ''}"
				/>
				<span class="truncate">
					{joining ? t('dialogs.collab_invite.joining') : t('dialogs.collab_invite.join')}
				</span>
			</Button>
		</div>
	</Dialog.Content>
</Dialog.Root>

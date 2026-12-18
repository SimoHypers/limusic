<script lang="ts">
	// "Edit playlist" on a playlist you own: name, description, visibility, collaboration and a
	// cover of your own.
	//
	// The three text/visibility fields are one write, sent on Save and only for what actually
	// changed. The cover applies the moment a file is picked: it is stored on this machine (so it
	// draws instantly and offline) and uploaded to YouTube Music behind the picker. Collaboration
	// applies at once too, since turning it on is what hands back the invite link.
	import { untrack } from 'svelte';
	import { open as pickFile } from '@tauri-apps/plugin-dialog';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import {
		ImageAdd02Icon,
		Delete02Icon,
		Copy01Icon,
		Tick02Icon,
		Link04Icon,
		Loading03Icon
	} from '@hugeicons/core-free-icons';
	import * as Dialog from '$lib/components/ui/dialog';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { Switch } from '$lib/components/ui/switch';
	import * as api from '$lib/api';
	import { copyText } from '$lib/clipboard';
	import { thumb } from '$lib/thumb';
	import { toast } from '$lib/player.svelte';
	import { t } from '$lib/i18n.svelte';

	/** What the page shows while YouTube catches up, and what it puts back if the write fails. */
	type Edit = {
		title?: string;
		description?: string;
		privacy?: string;
		collaborative?: boolean;
		cover?: string;
	};

	let {
		open = $bindable(false),
		id,
		title,
		description,
		privacy,
		collaborative,
		cover,
		fallback,
		onchange
	}: {
		open: boolean;
		id: string;
		title?: string;
		description?: string;
		privacy?: string;
		collaborative?: boolean;
		/** Custom artwork already stored for this playlist. */
		cover?: string;
		/** YouTube's own artwork, shown when there is no custom one. */
		fallback?: string;
		onchange: (patch: Edit) => void;
	} = $props();

	let draftName = $state('');
	let draftDescription = $state('');
	let isPublic = $state(false);
	let isCollaborative = $state(false);
	let collabBusy = $state(false);
	// Each request mints a new link (ytmusicapi documents a fresh token per call), so none is kept
	// between openings: one shows only once it has been asked for here.
	let inviteLink = $state<string | null>(null);
	let copied = $state(false);
	let saving = $state(false);
	let removing = $state(false);

	// Fill the form from the page each time it opens, so a cancelled edit leaves nothing behind.
	// Only `open` is tracked: collaboration and the cover patch the page while the dialog is up,
	// and a re-run then would throw away the draft and the invite link that just came back.
	$effect(() => {
		if (!open) return;
		untrack(() => {
			draftName = title ?? '';
			draftDescription = description ?? '';
			isPublic = privacy === 'PUBLIC';
			isCollaborative = !!collaborative;
			inviteLink = null;
			copied = false;
		});
	});

	const preview = $derived(thumb(cover ?? fallback, 400));
	// Kept on this machine (#251): nobody else can see it, so there is no visibility to set, and the
	// artwork has no account to upload to.
	const local = $derived(api.isLocalPlaylist(id));

	async function pickCover() {
		// JPEG and PNG only, because that is what YouTube's uploader accepts (WebP comes back 415).
		// Keeping the picker to those beats letting someone choose a file that can only ever be
		// this machine's copy.
		const picked = await pickFile({
			multiple: false,
			title: t('dialogs.edit_playlist.pick_artwork'),
			filters: [{ name: t('dialogs.edit_playlist.image_filter'), extensions: ['jpg', 'jpeg', 'png'] }]
		});
		if (typeof picked === 'string') await storeCover(picked);
	}

	// Picking answers as soon as the file is copied. Removing waits on YouTube, because its own
	// thumbnail is the cover being removed: dropping the local copy first would swap the header to
	// that same image and only reach the rebuilt collage a beat later.
	async function storeCover(path: string | null) {
		if (removing) return;
		removing = path === null;
		try {
			const { cover: saved, thumbnail } = await api.setPlaylistCover(id, path);
			onchange({ cover: saved ?? undefined, ...(thumbnail ? { thumbnail } : {}) });
		} catch (e) {
			toast.error(String(e));
		} finally {
			removing = false;
		}
	}

	function collabError(e: unknown): string {
		if (e === api.COLLAB_REFUSED) return t('toasts.collab_refused');
		if (e === api.COLLAB_LEFT_UNLISTED) return t('toasts.collab_left_unlisted');
		return String(e);
	}

	// A private playlist takes no collaborators, so turning it on makes the playlist unlisted first.
	async function toggleCollaborate(next: boolean) {
		if (collabBusy) return;
		collabBusy = true;
		isCollaborative = next;
		const unlist = next && privacy === 'PRIVATE';
		try {
			inviteLink = await api.setPlaylistCollaboration(id, next, unlist);
			onchange({ collaborative: next, ...(unlist ? { privacy: 'UNLISTED' } : {}) });
			if (!next) toast.success(t('toasts.collab_disabled'));
		} catch (e) {
			isCollaborative = !next;
			if (e === api.COLLAB_LEFT_UNLISTED) onchange({ privacy: 'UNLISTED' });
			toast.error(collabError(e));
		} finally {
			collabBusy = false;
		}
	}

	async function getInviteLink() {
		if (collabBusy) return;
		collabBusy = true;
		try {
			inviteLink = await api.getPlaylistInviteLink(id);
		} catch (e) {
			toast.error(collabError(e));
		} finally {
			collabBusy = false;
		}
	}

	function copyInviteLink() {
		if (!inviteLink) return;
		copyText(inviteLink).then(
			() => {
				copied = true;
				setTimeout(() => (copied = false), 1500);
			},
			() => toast.error(t('toasts.could_not_copy_link'))
		);
	}

	async function save() {
		// Wait for collaboration to settle: Off picks unlisted or private by whether it is on.
		if (saving || collabBusy) return;
		const name = draftName.trim();
		const changes: Parameters<typeof api.editPlaylistDetails>[1] = {};
		if (name && name !== title) changes.name = name;
		if (draftDescription !== (description ?? '')) changes.description = draftDescription;
		// Off means private, except on a playlist open to collaborators: private would shut them
		// out, so it goes unlisted instead.
		if (isPublic !== (privacy === 'PUBLIC'))
			changes.privacy = isPublic ? 'PUBLIC' : isCollaborative ? 'UNLISTED' : 'PRIVATE';
		if (!Object.keys(changes).length) {
			open = false;
			return;
		}
		const before: Edit = { title, description, privacy };
		saving = true;
		onchange({
			title: changes.name ?? title,
			description: changes.description ?? description,
			privacy: changes.privacy ?? privacy
		});
		open = false;
		try {
			await api.editPlaylistDetails(id, changes);
			toast.success(t('toasts.playlist_updated'));
		} catch (e) {
			onchange(before);
			toast.error(String(e));
		} finally {
			saving = false;
		}
	}
</script>

<Dialog.Root bind:open>
	<Dialog.Content class="sm:max-w-xl">
		<Dialog.Header>
			<Dialog.Title>{t('dialogs.edit_playlist.title')}</Dialog.Title>
			<Dialog.Description>{t('dialogs.edit_playlist.desc_placeholder')}</Dialog.Description>
		</Dialog.Header>
		<form
			class="flex flex-col gap-4"
			onsubmit={(e) => {
				e.preventDefault();
				save();
			}}
		>
			<div class="flex gap-4">
				<div class="flex shrink-0 flex-col items-center gap-1.5">
					<button
						type="button"
						class="group relative h-32 w-32 cursor-pointer overflow-hidden rounded-xl border bg-muted"
						onclick={pickCover}
						aria-label={t('dialogs.edit_playlist.change_cover')}
					>
						{#if preview}
							<img src={preview} alt="" class="h-full w-full object-cover" />
						{/if}
						<!-- One conditional base opacity, not `opacity-0` plus a second `opacity-100`:
						     two utilities of the same specificity are settled by stylesheet order, so
						     the prompt could stay invisible on the playlist that most needs it. -->
						<span
							class="absolute inset-0 flex flex-col items-center justify-center gap-1 bg-black/60 text-xs font-medium text-white transition group-hover:shown group-focus-visible:shown {preview
								? 'opacity-0'
								: 'shown'}"
						>
							<HugeiconsIcon icon={ImageAdd02Icon} class="h-6 w-6" />
							{t('dialogs.edit_playlist.change_cover')}
						</span>
					</button>
					{#if cover}
						<Button
							type="button"
							variant="ghost"
							size="sm"
							class="gap-1.5 text-xs text-muted-foreground"
							onclick={() => storeCover(null)}
							disabled={removing}
						>
							<HugeiconsIcon icon={Delete02Icon} class="h-3.5 w-3.5" />
							{removing ? t('common.loading') : t('dialogs.edit_playlist.remove_cover')}
						</Button>
					{/if}
				</div>
				<div class="flex min-w-0 flex-1 flex-col gap-3">
					<Input bind:value={draftName} placeholder={t('dialogs.edit_playlist.name_placeholder')} aria-label={t('dialogs.edit_playlist.name_label')} />
					<textarea
						bind:value={draftDescription}
						placeholder={t('dialogs.edit_playlist.desc_placeholder')}
						aria-label={t('dialogs.edit_playlist.desc_label')}
						rows="4"
						class="w-full flex-1 resize-none rounded-2xl border border-input bg-input/30 px-3 py-2 text-sm outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
					></textarea>
				</div>
			</div>
			{#if !local}
				<div class="divide-y divide-border/60 rounded-2xl border">
					<div class="flex items-center justify-between gap-4 px-3 py-2.5">
						<div class="min-w-0">
							<div class="text-sm font-medium">{t('common.public')}</div>
							<p class="text-xs text-muted-foreground">
								{isPublic
									? t('dialogs.edit_playlist.public_on')
									: isCollaborative || privacy === 'UNLISTED'
										? t('dialogs.edit_playlist.public_unlisted')
										: t('dialogs.edit_playlist.public_off')}
							</p>
						</div>
						<Switch bind:checked={isPublic} aria-label={t('a11y.public_playlist')} />
					</div>
					<div class="flex flex-col gap-2.5 px-3 py-2.5">
						<div class="flex items-center justify-between gap-4">
							<div class="min-w-0">
								<div class="text-sm font-medium">{t('dialogs.edit_playlist.collaborate')}</div>
								<p class="text-xs text-muted-foreground">
									{isCollaborative
										? t('dialogs.edit_playlist.collaborate_on')
										: privacy === 'PRIVATE'
											? t('dialogs.edit_playlist.collaborate_private_note')
											: t('dialogs.edit_playlist.collaborate_off')}
								</p>
							</div>
							<Switch
								checked={isCollaborative}
								disabled={collabBusy}
								onCheckedChange={toggleCollaborate}
								aria-label={t('a11y.collaborate_playlist')}
							/>
						</div>
						{#if isCollaborative}
							{#if inviteLink}
								<div class="flex items-center gap-1.5 rounded-xl border bg-muted/40 py-1 pl-2.5 pr-1">
									<input
										class="min-w-0 flex-1 bg-transparent py-1 text-xs text-muted-foreground outline-none"
										value={inviteLink}
										readonly
										aria-label={t('dialogs.edit_playlist.invite_link')}
										onfocus={(e) => e.currentTarget.select()}
									/>
									<Button
										type="button"
										variant="ghost"
										size="sm"
										class="h-7 gap-1 px-2 text-xs"
										onclick={copyInviteLink}
									>
										<HugeiconsIcon icon={Copy01Icon} altIcon={Tick02Icon} showAlt={copied} class="h-3.5 w-3.5" />
										{copied ? t('common.done') : t('dialogs.share.copy_link')}
									</Button>
								</div>
							{:else}
								<div>
									<Button
										type="button"
										variant="outline"
										size="sm"
										class="gap-1.5 text-xs"
										disabled={collabBusy}
										onclick={getInviteLink}
									>
										<HugeiconsIcon
											icon={collabBusy ? Loading03Icon : Link04Icon}
											class="h-3.5 w-3.5 {collabBusy ? 'animate-spin' : ''}"
										/>
										{collabBusy ? t('common.loading') : t('dialogs.edit_playlist.get_invite_link')}
									</Button>
								</div>
							{/if}
						{/if}
					</div>
				</div>
			{/if}
			<p class="text-xs text-muted-foreground">
				{local
					? t('dialogs.edit_playlist.local_artwork_note')
					: t('dialogs.edit_playlist.artwork_note')}
			</p>
			<Dialog.Footer>
				<Button type="button" variant="outline" onclick={() => (open = false)}>{t('common.cancel')}</Button>
				<Button type="submit" disabled={saving || collabBusy || !draftName.trim()}>
					{saving ? t('common.loading') : t('dialogs.edit_playlist.save_btn')}
				</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>

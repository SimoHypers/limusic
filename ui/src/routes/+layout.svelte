<script lang="ts">
	import './layout.css';
	import favicon from '$lib/assets/favicon.svg';
	import { ModeWatcher, mode } from 'mode-watcher';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import {
		CheckmarkCircle02Icon,
		AlertCircleIcon,
		InformationCircleIcon,
		Cancel01Icon
	} from '@hugeicons/core-free-icons';
	import { browser } from '$app/environment';
	import { afterNavigate } from '$app/navigation';
	import { cancelRestore, restoreTo } from '$lib/scrollrestore';
	import { onMount, untrack } from 'svelte';
	import { getCurrentWindow } from '@tauri-apps/api/window';
	import { listen } from '@tauri-apps/api/event';
	import { fly } from 'svelte/transition';
	import { cubicOut } from 'svelte/easing';
	import {
		appearance,
		applyArtworkAccent,
		prewarmArtworkAccent,
		refreshArtworkAccent,
		initTheme
	} from '$lib/theme.svelte';
	import { loadAppIcon } from '$lib/appicon.svelte';
	import { watchLimusic } from '$lib/limusic.svelte';
	import { thumb } from '$lib/thumb';
	import { t } from '$lib/i18n.svelte';
	import { blockForeignDrag, blockStrayDrag, dragScroll } from '$lib/dnd';
	import { notePress, skipSelectClick, suppressNative } from '$lib/menu';
	import Sidebar from '$lib/components/Sidebar.svelte';
	import Titlebar from '$lib/components/Titlebar.svelte';
	import ResizeBorders from '$lib/components/ResizeBorders.svelte';
	import PlayerBar from '$lib/components/PlayerBar.svelte';
	import QueuePanel from '$lib/components/QueuePanel.svelte';
	import LyricsPanel from '$lib/components/LyricsPanel.svelte';
	import CommentsPanel from '$lib/components/CommentsPanel.svelte';
	import AddToPlaylist from '$lib/components/AddToPlaylist.svelte';
	import NewPlaylistDialog from '$lib/components/NewPlaylistDialog.svelte';
	import SettingsDialog from '$lib/components/SettingsDialog.svelte';
	import TempoPitchDialog from '$lib/components/TempoPitchDialog.svelte';
	import ShareDialog from '$lib/components/ShareDialog.svelte';
	import ChannelPicker from '$lib/components/ChannelPicker.svelte';
	import ListenTogether from '$lib/components/ListenTogether.svelte';
	import LinkDialog from '$lib/components/LinkDialog.svelte';
	import LinkSharePrompt from '$lib/components/LinkSharePrompt.svelte';
	import ImportDialog from '$lib/components/ImportDialog.svelte';
	import BackupDialog from '$lib/components/BackupDialog.svelte';
	import KaraokeSetupDialog from '$lib/components/KaraokeSetupDialog.svelte';
	import { handleImportDrop, initImport } from '$lib/import.svelte';
	import MiniPlayer from '$lib/components/MiniPlayer.svelte';
	import NowPlaying from '$lib/components/NowPlaying.svelte';
	import TheaterMode from '$lib/components/TheaterMode.svelte';
	import Recap from '$lib/components/Recap.svelte';
	import VideoSurface from '$lib/components/VideoSurface.svelte';
	import CommandPalette from '$lib/components/CommandPalette.svelte';
	import KeyboardShortcuts from '$lib/components/KeyboardShortcuts.svelte';
	import { Button } from '$lib/components/ui/button';
	import { auth, initApp, np, pageCover, playback, prefs, toast, ui } from '$lib/player.svelte';
	import { autoBackupStatus, diagnostics, isLocalId, moveLyricDrafts } from '$lib/api';
	import { syncBackupWebPrefs } from '$lib/automatic-backup';
	import { watchWebPrefs } from '$lib/webprefs';
	import { copyText } from '$lib/clipboard';
	import { video } from '$lib/video.svelte';
	import { initWin, windowCorners } from '$lib/win.svelte';
	import { initZoom } from '$lib/zoom.svelte';
	import { initShortcuts } from '$lib/shortcuts';
	import { initErrorLog } from '$lib/errlog';
	import {
		updateState,
		availableMessage,
		installUpdate,
		openDownloadPage,
		checkForUpdatesQuiet,
		QUIET_INTERVAL_MS
	} from '$lib/updater.svelte';
	import { nativeState, nativeStatus, notNow, offerNativeOnce, switchToNative } from '$lib/native.svelte';

	// SvelteKit's `snapshot` keys a saved scroll to the *history entry*: two visits to the same URL
	// each restore the position they left at, where a URL→scroll Map would collapse both onto the
	// last save. Kit 2.69 reads `.snapshot` off the bound component *instance* (the generated
	// root.svelte does `bind:this`), so it must be exported from this script, not the module. This
	// covers every route that scrolls `<main>` (`$lib/scrollrestore`); /playlist/[id] scrolls its
	// own container and exports a snapshot of its own.
	let scroller = $state<HTMLElement | null>(null);
	/** Scroll offsets inside the page while it is out of rendering (below). */
	let parked: [Element, number, number][] | null = null;
	export const snapshot = {
		capture: () =>
			scroller ? (parked?.find(([el]) => el === scroller)?.[1] ?? scroller.scrollTop) : null,
		restore: (y: unknown) => {
			if (!scroller || typeof y !== 'number') return;
			restoreTo(scroller, y);
		}
	};
	// The page under the player view or theater is out of rendering while one of them covers it.
	// Left in, it paid for every restyle nobody could see: a song change restyles the document, and
	// with Home under the player view it took twice the main-thread time it does without
	// (docs/UI-PERFORMANCE.md), which is what showed up as a hitch in a game on another monitor.
	// display:none forgets every scroll offset inside, so the scrolled elements are parked and put
	// back. Both views close on navigation; `snapshot.capture` reads the parked offset all the same.
	$effect(() => {
		const covered = pageCover.player || pageCover.theater || pageCover.recap;
		untrack(() => {
			const main = scroller;
			if (!main || covered === (parked !== null)) return;
			if (covered) {
				parked = [main, ...main.querySelectorAll('*')]
					.filter((el) => el.scrollTop || el.scrollLeft)
					.map((el) => [el, el.scrollTop, el.scrollLeft]);
				main.style.display = 'none';
			} else {
				main.style.display = '';
				for (const [el, top, left] of parked!) {
					el.scrollTop = top;
					el.scrollLeft = left;
				}
				parked = null;
			}
		});
	});
	afterNavigate((nav) => {
		if (!scroller || !nav.to) return;
		// Kit invokes snapshot.restore after afterNavigate on its own, so back/forward needs
		// nothing here. Direct navigation (a link, the sidebar, a fresh history entry) starts at
		// the top instead.
		if (nav.type === 'popstate') return;
		// A direct navigation mid-restore must kill the settle loop — a link clicked while the
		// previous page's restore was still re-applying would otherwise keep writing y beneath it.
		cancelRestore();
		scroller.scrollTop = 0;
	});

	let { children } = $props();
	// Queue and lyrics toggle independently and both float over the page rather than docking into
	// it — two docked columns squeezed the content down to an unusable strip. At lg+ they sit side
	// by side over the content; narrower, they stack (see QueuePanel / LyricsPanel).
	// Comments take the lyrics' slot rather than a third column, so the two are exclusive with each
	// other (opening one closes the other) and everything that offsets for "the lyrics panel" counts
	// either as that one slot.
	let queueOpen = $state(false);
	let lyricsOpen = $state(false);
	let commentsOpen = $state(false);
	// Two ways the now-playing view and these panels can divide the same two buttons, picked in
	// settings (#62). Tabbed (the default): the view carries queue and lyrics itself, so the panels
	// step aside for it and the bar's buttons switch its tabs. Off: these are the only owner, the
	// buttons always mean the panels, and the panels float over that view like they float over a
	// page, so opening it costs you nothing you had open.
	const tabbed = $derived(np.open && appearance.tabbedPlayer);
	// Stepping aside hides the panels without closing them, so closing the view brings back
	// whatever was open before it (#365).
	const showQueue = $derived(queueOpen && !tabbed);
	const showLyrics = $derived(lyricsOpen && !tabbed);
	const showComments = $derived(commentsOpen && !tabbed);
	// A local file has no YouTube comments, and the bar and the view hide their comments buttons for
	// it, so nothing could close them: comments count as closed. Docked, the panel goes; tabbed, the
	// view goes back to the tab that was open before comments. Opened again on a YouTube track as usual.
	let tabBeforeComments = $state<'queue' | 'lyrics'>('queue');
	$effect(() => {
		if (np.tab !== 'comments') tabBeforeComments = np.tab;
	});
	$effect(() => {
		if (!playback.now || !isLocalId(playback.now.videoId)) return;
		commentsOpen = false;
		if (np.tab === 'comments') np.tab = tabBeforeComments;
	});

	// "Adapt colors to artwork": re-run on every track change and on the toggle itself. The 120px
	// cover is the one the player bar has already loaded, so this costs no extra request. A Matugen
	// palette owns every colour while it's on, so the artwork stands down.
	const artworkTint = $derived(appearance.artworkAccent && !appearance.matugen);
	$effect(() => {
		applyArtworkAccent(artworkTint ? thumb(playback.now?.thumbnail, 120) : null);
	});
	// The accent is banded against the active theme (a cover's colour that reads on a light page is
	// mud on a dark one, #137), so flipping light/dark has to re-derive it from the same cover.
	$effect(() => {
		refreshArtworkAccent(mode.current === 'dark');
	});
	// Same colour, one track early. Reading it off the queue instead of the track change means the
	// palette starts moving on the frame the artwork swaps, not after a fetch and a decode.
	$effect(() => {
		if (!artworkTint) return;
		const q = playback.queue;
		prewarmArtworkAccent(thumb(q.items[q.currentIndex + 1]?.thumbnail, 120));
	});

	// The recovery notice's copy button (#807): the same report as Settings > About. The reload
	// kept the Rust process, so the log in it still holds the crash or the hang.
	let recoveryCopy = $state<'idle' | 'busy' | 'copied'>('idle');
	async function copyRecoveryDiagnostics() {
		recoveryCopy = 'busy';
		try {
			await copyText(await diagnostics());
			recoveryCopy = 'copied';
			setTimeout(() => (recoveryCopy = 'idle'), 2500);
		} catch (e) {
			recoveryCopy = 'idle';
			toast.error(String(e));
		}
	}

	// The mini player runs this same SPA in a second window (Rust `mini.rs`), so the window label is
	// what tells the two apart: `mini` gets the widget instead of the app chrome, and none of the
	// routes below it are ever rendered. Constant for the window's lifetime.
	const isMini = browser && getCurrentWindow().label === 'mini';

	// Apply the saved accent color before the first paint (ssr=false → nothing renders until now).
	if (browser) initTheme();
	// The custom app icon (#173) is a file on disk, so the titlebar has to ask Rust for it.
	if (browser) loadAppIcon();

	// Wire the Tauri event bridge once for the whole app; teardown on destroy. Check for an update
	// on every app open (silent unless one exists).
	onMount(() => {
		// Before the mini-window bail-out: both windows run this SPA and both can throw.
		initErrorLog();
		if (isMini) {
			// The widget gets the transport keys too. No zoom: it is a fixed-size card.
			const teardownMiniApp = initApp(true);
			const teardownMiniKeys = initShortcuts(true);
			return () => {
				teardownMiniApp();
				teardownMiniKeys();
			};
		}
		// First: it reveals the window (see initWin).
		const teardownWin = initWin();
		// The new Limusic's banner waits for the update check, which takes the same spot first.
		checkForUpdatesQuiet().then(offerNativeOnce);
		void moveLyricDrafts();
		// Repeat while the app stays open: ✕ hides to tray by default, so this component can stay
		// mounted for days and a mount-only check would never see a release published in between.
		const updateTimer = setInterval(checkForUpdatesQuiet, QUIET_INTERVAL_MS);
		const teardownApp = initApp();
		const teardownLimusic = watchLimusic();
		const teardownZoom = initZoom();
		const teardownShortcuts = initShortcuts();
		initImport();
		let syncing = false;
		let changed = false;
		let mounted = true;
		const syncPrefs = async () => {
			changed = true;
			if (syncing) return;
			syncing = true;
			while (mounted && changed) {
				changed = false;
				try {
					await syncBackupWebPrefs();
				} catch (error) {
					console.error('Could not cache web preferences for automatic backup', error);
				}
			}
			syncing = false;
		};
		const stopWatchingPrefs = watchWebPrefs(syncPrefs);
		window.addEventListener('storage', syncPrefs);
		let reportedBackupFailure = false;
		const showBackupFailure = (error: string) => {
			reportedBackupFailure = true;
			toast.error(t('settings.data.auto_backup_failed', { error }));
		};
		const backupListener = listen<string>('auto-backup-failed', ({ payload: error }) => {
			showBackupFailure(error);
		}).catch((error) => {
			console.error('Automatic backup listener failed', error);
		});
		void backupListener.then(async () => {
			// A persisted schedule can fail before the webview has mounted.
			const status = await autoBackupStatus();
			if (mounted && !reportedBackupFailure && status.schedule.enabled && status.error) {
				showBackupFailure(status.error);
			}
		}).catch((error) => console.error('Could not read automatic backup status', error));
		void syncPrefs();
		return () => {
			mounted = false;
			stopWatchingPrefs();
			window.removeEventListener('storage', syncPrefs);
			void backupListener.then((unlisten) => unlisten?.());
			clearInterval(updateTimer);
			teardownApp();
			teardownLimusic();
			teardownWin();
			teardownZoom();
			teardownShortcuts();
		};
	});
</script>

<!-- oncontextmenu: the app's own menus handle their right-click and stop the event, so anything
     that reaches the window is a place where WebKit would have offered back / reload / inspect.
     Text fields and selections keep the native menu (see `suppressNative`). A click that ends a
     drag-select reaches nothing (`skipSelectClick`, #262). -->
<!-- A Spotify export, CSV or link dropped anywhere opens the import (#375); anything else foreign is
     refused as before. -->
<svelte:window
	ondragstartcapture={blockStrayDrag}
	ondragover={blockForeignDrag}
	ondrop={(e) => handleImportDrop(e) || blockForeignDrag(e)}
	oncontextmenu={suppressNative}
	onpointerdowncapture={notePress}
	onclickcapture={skipSelectClick}
/>

<svelte:head><link rel="icon" href={favicon} /></svelte:head>
<ModeWatcher />

<!-- The mini player is the whole window when it is the window: no titlebar, no sidebar, no routes,
     and no toasts (a banner would cover most of a 560x180 widget). -->
{#if isMini}
	<MiniPlayer />
{:else}
	<!-- The window itself is transparent; this root paints the background and, when not maximized,
	     rounds the corners (the compositor can't round an undecorated window for us on Linux).
	     Theater mode counts as maximized here: it is fullscreen, and rounding it clips the corners
	     of a view that is meant to reach every edge (#139). With a system frame (win.chrome), or on
	     Windows 11, the compositor rounds for us, so ours would only fight it (#504).
	     Invisible while theater mode shows mpv's picture: theater is transparent over the hole, and
	     the titlebar, sidebar or player bar under it would paint over the video. -->
	<div
		data-app-shell
		data-video-hole={video.hole ? '' : undefined}
		class="relative flex h-screen flex-col overflow-hidden text-foreground {video.hole
			? ''
			: 'bg-background'} {windowCorners()} {ui.theaterOpen && video.hole ? 'invisible' : ''}"
	>
		{#if video.hole}
			<!-- Linux: mpv draws the music video underneath the page (nativevideo.rs), so the page
			     paints its background everywhere except the picture's box: a spread shadow, not a
			     blur, so it costs one static paint. At -z-10 it sits under everything else, and the
			     root's own background and <main> step aside while it is up (both paint the box). -->
			<div
				aria-hidden="true"
				class="pointer-events-none visible absolute -z-10 rounded-2xl"
				style="left:{video.hole.x}px;top:{video.hole.y}px;width:{video.hole.w}px;height:{video.hole
					.h}px;box-shadow:0 0 0 100vmax var(--background)"
			></div>
		{/if}
		<ResizeBorders />
		<Titlebar />
		<!-- relative: the queue and lyrics panels are absolute overlays inside it (see QueuePanel). -->
		<div class="relative flex min-h-0 flex-1">
			<Sidebar />
			<!-- dragScroll: dragging a card up to home's Shortcuts grid has to be possible from anywhere in
			     the feed, so aiming at the top edge scrolls this container while the drag is in flight. -->
			<main
				data-app-main
				class="min-w-0 flex-1 overflow-y-auto {video.hole ? 'invisible' : ''}"
				bind:this={scroller}
				{@attach dragScroll}
			>
				<!-- Remount the current page on sign-in/out so it refetches with the new account, and on
				     a refresh (titlebar button / F5), which drops the browse cache first. -->
				{#key `${auth.epoch}:${ui.epoch}`}
					{@render children()}
				{/key}
			</main>
			<!-- Always mounted, unlike the player view below it: it owns the one <video> element, which
			     has to keep playing while the view is closed. It renders nothing but a zero-sized
			     parking container until the view borrows the picture. Not on Linux, where mpv draws the
			     picture itself (prefs.nativeVideo). -->
			{#if !prefs.nativeVideo}<VideoSurface />{/if}
			{#if np.open && playback.now}<NowPlaying
					queueOpen={showQueue}
					lyricsOpen={showLyrics || showComments}
					onLyrics={() => ((lyricsOpen = true), (commentsOpen = false))}
				/>{/if}
			<!-- Lyrics before queue: side by side over the page, lyrics on the left, queue on the right. -->
			{#if showLyrics}<LyricsPanel onClose={() => (lyricsOpen = false)} queueOpen={showQueue} />{/if}
			{#if showComments}<CommentsPanel
					onClose={() => (commentsOpen = false)}
					queueOpen={showQueue}
				/>{/if}
			{#if showQueue}<QueuePanel onClose={() => (queueOpen = false)} />{/if}
		</div>
		{#if playback.now}
			<!-- Slides up from its own height on first play; leaves instantly (bar removal is rare).
			     z-20 on the wrapper, not the bar: the intro's transform makes this a stacking context,
			     so a z on the footer inside would be trapped under it. The now-playing view is z-20 and
			     earlier in the DOM, which is what puts it behind the bar as it slides in and out. -->
			<div class="relative z-20" in:fly={{ y: 64, duration: 250, easing: cubicOut }}>
				<PlayerBar
					onToggleQueue={() => (tabbed ? (np.tab = 'queue') : (queueOpen = !queueOpen))}
					queueOpen={tabbed ? np.tab === 'queue' : queueOpen}
					onToggleLyrics={() => {
						if (tabbed) np.tab = 'lyrics';
						else {
							lyricsOpen = !lyricsOpen;
							if (lyricsOpen) commentsOpen = false;
						}
					}}
					lyricsOpen={tabbed ? np.tab === 'lyrics' : lyricsOpen}
					onToggleComments={() => {
						if (tabbed) np.tab = 'comments';
						else {
							commentsOpen = !commentsOpen;
							if (commentsOpen) lyricsOpen = false;
						}
					}}
					commentsOpen={tabbed ? np.tab === 'comments' : commentsOpen}
				/>
			</div>
		{/if}
	</div>

	<!-- Theater mode covers everything, titlebar included, and puts the window in fullscreen for as
	     long as it is mounted. Nothing playing means nothing to show, and that guard is also what
	     closes it (and leaves fullscreen) when the queue runs out. -->
	{#if ui.theaterOpen && playback.now}<TheaterMode />{/if}
	{#if ui.recapOpen}<Recap />{/if}

	<CommandPalette />
	<KeyboardShortcuts />
	<AddToPlaylist />
	<NewPlaylistDialog />
	<ShareDialog />
	<SettingsDialog />
	<TempoPitchDialog bind:open={ui.tempoPitchOpen} />
	<ChannelPicker />
	<ListenTogether />
	<LinkDialog />
	<LinkSharePrompt />
	<ImportDialog />
	<BackupDialog />
	<KaraokeSetupDialog />

	<!-- The notification banners below run at z-[100]. Dialogs and menus sit at z-50 and portal to
	     <body>, so a z-50 banner loses the tie on DOM order and hides behind an open modal. A banner
	     with buttons also needs pointer-events-auto: an open dialog sets `pointer-events: none` on
	     <body>, so without it the banner shows above the modal but its buttons can't be clicked.
	     All are centred by a full-width flex row, never left-1/2 + -translate-x-1/2: an odd width
	     makes that a half-pixel offset and WebKitGTK resamples the layer, so the text goes soft
	     (the dialog fix in #75). Each has its own height so they can show together: update at
	     bottom-24, toast at bottom-40, recovery at bottom-56. -->
	<!-- The page was reloaded after its web process crashed or hung (#807). Never silent: it stays
	     until closed. Above theater mode (z-40) too, since that covers the whole window. -->
	{#if ui.webRecovery}
		<div
			transition:fly={{ y: 16, duration: 220, easing: cubicOut }}
			class="pointer-events-none fixed inset-x-0 bottom-56 z-[100] flex justify-center px-4"
		>
			<div
				role="alert"
				class="pointer-events-auto flex items-center gap-3 rounded-lg border bg-card px-4 py-2 text-sm shadow-lg"
			>
				<HugeiconsIcon icon={AlertCircleIcon} class="h-4 w-4 shrink-0 text-muted-foreground" />
				<span class="min-w-0">
					{ui.webRecovery.reason === 'unresponsive'
						? t('recovery.unresponsive')
						: t('recovery.crashed')}
				</span>
				<Button
					size="sm"
					variant="outline"
					class="shrink-0"
					disabled={recoveryCopy === 'busy'}
					onclick={copyRecoveryDiagnostics}
				>
					{recoveryCopy === 'copied'
						? t('settings.about.diagnostics_copied')
						: t('settings.about.diagnostics')}
				</Button>
				<Button
					variant="ghost"
					size="icon-sm"
					class="-mr-2 shrink-0 text-muted-foreground hover:text-foreground"
					aria-label={t('common.close')}
					onclick={() => (ui.webRecovery = null)}
				>
					<HugeiconsIcon icon={Cancel01Icon} strokeWidth={2} />
				</Button>
			</div>
		</div>
	{/if}

	{#if updateState.available}
		<div
			transition:fly={{ y: 16, duration: 220, easing: cubicOut }}
			class="pointer-events-none fixed inset-x-0 bottom-24 z-[100] flex justify-center px-4"
		>
			<div
				class="pointer-events-auto flex items-center gap-3 rounded-lg border bg-card px-4 py-2 text-sm shadow-lg"
			>
				<span>{availableMessage(updateState.available)}</span>
				{#if updateState.canInstall}
					<Button size="sm" onclick={installUpdate} disabled={updateState.installing}>
						{updateState.installing ? t('common.loading') : t('settings.about.install_update')}
					</Button>
				{:else}
					<!-- Packaged build (.rpm, AUR): the updater can only rewrite an AppImage, so send them
					     to the releases page and let their package manager do it. -->
					<Button size="sm" onclick={openDownloadPage}>{t('settings.about.download_page')}</Button>
				{/if}
				{#if !updateState.installing}
					<Button
						variant="ghost"
						size="icon-sm"
						class="-mr-2 text-muted-foreground hover:text-foreground"
						aria-label={t('common.close')}
						onclick={() => (updateState.available = null)}
					>
						<HugeiconsIcon icon={Cancel01Icon} strokeWidth={2} />
					</Button>
				{/if}
			</div>
		</div>
	{/if}

	{#if nativeState.banner && !updateState.available}
		<div
			transition:fly={{ y: 16, duration: 220, easing: cubicOut }}
			class="pointer-events-none fixed inset-x-0 bottom-24 z-[100] flex justify-center px-4"
		>
			<div
				class="pointer-events-auto flex max-w-xl items-center gap-3 rounded-lg border bg-card px-4 py-2 text-sm shadow-lg"
			>
				<span class="min-w-0">{nativeState.error || nativeStatus() || t('try_native.banner')}</span>
				{#if !nativeState.error}
					<Button size="sm" class="shrink-0" onclick={switchToNative} disabled={nativeState.progress !== null || updateState.installing}>
						{t('try_native.try')}
					</Button>
				{/if}
				{#if nativeState.progress === null}
					<Button variant="ghost" size="sm" class="shrink-0" onclick={notNow}>
						{nativeState.error ? t('common.close') : t('try_native.not_now')}
					</Button>
				{/if}
			</div>
		</div>
	{/if}

	{#if ui.toast}
		{@const t = ui.toast}
		<div
			transition:fly={{ y: 16, duration: 220, easing: cubicOut }}
			class="pointer-events-none fixed inset-x-0 bottom-40 z-[100] flex justify-center px-4"
		>
			<div
				class="pointer-events-auto flex items-center gap-2 rounded-lg border bg-card px-4 py-2 text-sm shadow-lg"
			>
				<!-- Three branches instead of a ternary on `icon`: HugeiconsIcon freezes `icon` at mount, so a
				     new toast replacing a visible one would keep the old glyph. -->
				{#if t.kind === 'success'}
					<HugeiconsIcon icon={CheckmarkCircle02Icon} class="h-4 w-4 shrink-0 text-primary" />
				{:else if t.kind === 'error'}
					<HugeiconsIcon icon={AlertCircleIcon} class="h-4 w-4 shrink-0 text-destructive" />
				{:else}
					<HugeiconsIcon
						icon={InformationCircleIcon}
						class="h-4 w-4 shrink-0 text-muted-foreground"
					/>
				{/if}
				{t.msg}
				{#if t.action}
					{@const action = t.action}
					<Button
						size="sm"
						variant="outline"
						class="-my-1 ml-1 h-7"
						onclick={() => {
							ui.toast = null;
							action.run();
						}}
					>
						{action.label}
					</Button>
				{/if}
			</div>
		</div>
	{/if}
{/if}

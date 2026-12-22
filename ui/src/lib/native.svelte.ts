// The new Limusic (D119 on feat/gpui-native). It is this app's next update: updater.svelte.ts offers
// it in the update banner and under Check for updates, and Update runs `switchToNative`, which has
// Rust install it in this app's place (src-tauri/src/native.rs) and start it, and this app quits.
// While its channel holds a beta, Settings > About has a Try row for it too.
import {
	moveLyricDrafts,
	nativeOffer,
	onNativeProgress,
	openExternal,
	tryNative,
	type NativeOffer
} from './api';
import { syncBackupWebPrefs } from './automatic-backup';
import { t } from './i18n.svelte';
import { toast } from './player.svelte';
import { updateState } from './updater.svelte';

export const nativeState = $state({
	offer: null as NativeOffer | null,
	/** Download percent while the switch runs; 100 is the install. */
	progress: null as number | null,
	error: ''
});

let asked: Promise<void> | null = null;

/** Asks the channel, or reuses this run's answer: Settings does, an update check asks again (the
 *  app stays open for days). A failure asks again next time. */
export function loadNativeOffer(again = false): Promise<void> {
	if (again) asked = null;
	asked ??= nativeOffer()
		.then((o) => void (nativeState.offer = o))
		.catch((e) => {
			asked = null;
			console.error('native offer', e);
		});
	return asked;
}

/** What the switch is doing, or '' when it is not running. */
export function nativeStatus(): string {
	const p = nativeState.progress;
	if (p === null) return '';
	return p >= 100 ? t('try_native.installing') : t('try_native.downloading', { percent: p });
}

/** Install the new Limusic: on success this app quits (on Windows the native setup takes over). */
export async function switchToNative() {
	const offer = nativeState.offer;
	if (!offer || nativeState.progress !== null || updateState.installing) return;
	if (!offer.canSwitch) {
		openExternal(offer.url).catch((e) => toast.error(t('toasts.browser_failed', { error: String(e) })));
		return;
	}
	nativeState.error = '';
	nativeState.progress = 0;
	// One install at a time: both replace this app. The update buttons are disabled meanwhile.
	updateState.installing = true;
	const unlisten = await onNativeProgress((p) => (nativeState.progress = p));
	try {
		await moveLyricDrafts();
		// What the new app takes the theme, the pins and the light or dark choice from. Synced at
		// every start and change too, so a failure here only costs what changed since.
		await syncBackupWebPrefs().catch((e) => console.error('web preferences', e));
		await tryNative();
	} catch (e) {
		const f = e as { selfCheck?: boolean; detail?: string };
		nativeState.error = t(f.selfCheck ? 'try_native.self_check_failed' : 'try_native.failed', {
			error: f.detail ?? String(e)
		});
		nativeState.progress = null;
		updateState.installing = false;
	} finally {
		unlisten();
	}
}

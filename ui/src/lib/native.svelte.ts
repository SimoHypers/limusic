// The new Limusic's beta (D119 on feat/gpui-native): offered once by a banner, and for good in
// Settings > About. Try it has Rust install it in this app's place through the updater
// (src-tauri/src/native.rs) and start it, and this app quits.
import {
	getSettings,
	moveLyricDrafts,
	nativeOffer,
	onNativeProgress,
	openExternal,
	tryNative,
	type NativeOffer
} from './api';
import { t } from './i18n.svelte';
import { toast } from './player.svelte';
import { updateState } from './updater.svelte';

/** Set once the banner was answered either way: it never comes back. */
const ANSWERED = 'limusic:nativeOfferAnswered';

export const nativeState = $state({
	offer: null as NativeOffer | null,
	banner: false,
	/** Download percent while Try it runs; 100 is the install. */
	progress: null as number | null,
	error: ''
});

let asked: Promise<void> | null = null;

/** Asks the channel once per run; the banner and Settings share the answer. A failure asks again
 *  next time. */
export function loadNativeOffer(): Promise<void> {
	asked ??= nativeOffer()
		.then((o) => void (nativeState.offer = o))
		.catch((e) => {
			asked = null;
			console.error('native offer', e);
		});
	return asked;
}

/** At startup, after the update check: the banner, until answered, where Try it does the whole
 *  job. Update banners switched off keep this one off too. */
export async function offerNativeOnce() {
	if (localStorage.getItem(ANSWERED)) return;
	if ((await getSettings()).update_banner === 'false') return;
	await loadNativeOffer();
	nativeState.banner = !!nativeState.offer?.canSwitch;
}

export function notNow() {
	localStorage.setItem(ANSWERED, '1');
	nativeState.banner = false;
}

/** What Try it is doing, or '' when it is not running. */
export function nativeStatus(): string {
	const p = nativeState.progress;
	if (p === null) return '';
	return p >= 100 ? t('try_native.installing') : t('try_native.downloading', { percent: p });
}

/** Try it: on success this app quits (on Windows the native setup takes over). */
export async function switchToNative() {
	const offer = nativeState.offer;
	if (!offer || nativeState.progress !== null || updateState.installing) return;
	localStorage.setItem(ANSWERED, '1');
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

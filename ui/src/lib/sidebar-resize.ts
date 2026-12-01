// Resizable sidebar bounds and drag math. Pure so `sidebar-resize.check.ts` can verify every
// clamp and snap-to-collapse transition under plain Node.

/** Left navigation rail: current expanded `w-60` (240px) is the max, `w-16` (64px) is collapsed. */
export const LEFT_SIDEBAR_MAX = 240;
export const LEFT_SIDEBAR_MIN = 188;
export const LEFT_SIDEBAR_COLLAPSE_THRESHOLD = 140;
export const LEFT_SIDEBAR_EXPAND_THRESHOLD = 128;

/** Right Now Playing column: `md:w-[22rem]` (352px) / `xl:w-[26rem]` (416px) are the maxima. */
export const RIGHT_SIDEBAR_MAX_MD = 352;
export const RIGHT_SIDEBAR_MAX_XL = 416;
export const RIGHT_SIDEBAR_MIN = 256;

/** Floating right panels (Queue / Lyrics / Comments): current `w-80` (320px) is the max. */
export const SIDE_PANEL_MAX = 320;
export const SIDE_PANEL_MIN = 248;

export function clampWidth(raw: number, min: number, max: number): number {
	if (!Number.isFinite(raw)) return max;
	return Math.round(Math.min(max, Math.max(min, raw)));
}

export function clampLeftWidth(raw: number): number {
	return clampWidth(raw, LEFT_SIDEBAR_MIN, LEFT_SIDEBAR_MAX);
}

export function rightSidebarMax(viewportWidth: number): number {
	return viewportWidth >= 1280 ? RIGHT_SIDEBAR_MAX_XL : RIGHT_SIDEBAR_MAX_MD;
}

export function clampRightWidth(raw: number, maxWidth = RIGHT_SIDEBAR_MAX_XL): number {
	return clampWidth(raw, RIGHT_SIDEBAR_MIN, Math.max(RIGHT_SIDEBAR_MIN, maxWidth));
}

export function clampSidePanelWidth(raw: number): number {
	return clampWidth(raw, SIDE_PANEL_MIN, SIDE_PANEL_MAX);
}

/**
 * Resolve one pointer-move frame while dragging the left sidebar's right border.
 *
 * Squeezing past `LEFT_SIDEBAR_COLLAPSE_THRESHOLD` snaps into the collapsed rail while keeping
 * `lastExpandedWidth` intact so expanding via the collapse button restores the user's width.
 * Dragging outward from the collapsed rail past `LEFT_SIDEBAR_EXPAND_THRESHOLD` expands it again.
 */
export function resolveLeftDrag(
	rawWidth: number,
	wasCollapsed: boolean,
	lastExpandedWidth: number
): { collapsed: boolean; width: number } {
	const kept = clampLeftWidth(lastExpandedWidth);
	if (!wasCollapsed) {
		if (rawWidth <= LEFT_SIDEBAR_COLLAPSE_THRESHOLD) {
			return { collapsed: true, width: kept };
		}
		return { collapsed: false, width: clampLeftWidth(rawWidth) };
	}
	if (rawWidth >= LEFT_SIDEBAR_EXPAND_THRESHOLD) {
		return { collapsed: false, width: clampLeftWidth(rawWidth) };
	}
	return { collapsed: true, width: kept };
}

export function parseStoredWidth(
	raw: string | null,
	min: number,
	max: number,
	fallback: number
): number {
	if (!raw) return fallback;
	const n = Number(raw);
	if (!Number.isFinite(n)) return fallback;
	return clampWidth(n, min, max);
}

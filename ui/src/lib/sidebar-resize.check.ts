// Self-check for sidebar resize clamping and snap-to-collapse math, run by `pnpm test`.
import {
	LEFT_SIDEBAR_COLLAPSE_THRESHOLD,
	LEFT_SIDEBAR_EXPAND_THRESHOLD,
	LEFT_SIDEBAR_MAX,
	LEFT_SIDEBAR_MIN,
	RIGHT_SIDEBAR_MAX_MD,
	RIGHT_SIDEBAR_MAX_XL,
	RIGHT_SIDEBAR_MIN,
	SIDE_PANEL_MAX,
	SIDE_PANEL_MIN,
	clampLeftWidth,
	clampRightWidth,
	clampSidePanelWidth,
	parseStoredWidth,
	resolveLeftDrag,
	rightSidebarMax
} from './sidebar-resize.ts';

function ok(cond: boolean, what: string): void {
	if (!cond) throw new Error(`FAIL: ${what}`);
}

// Left sidebar bounds: default/max is 240, min is conservative, never grows past max.
ok(clampLeftWidth(300) === LEFT_SIDEBAR_MAX, 'left clamps to max');
ok(clampLeftWidth(210) === 210, 'left keeps in-range width');
ok(clampLeftWidth(150) === LEFT_SIDEBAR_MIN, 'left clamps to min');
ok(clampLeftWidth(Number.NaN) === LEFT_SIDEBAR_MAX, 'left NaN falls back to max');

// Left sidebar snap-to-collapse when squeezed too far, preserving last expanded width.
const stayedMin = resolveLeftDrag(LEFT_SIDEBAR_MIN - 10, false, 220);
ok(!stayedMin.collapsed && stayedMin.width === LEFT_SIDEBAR_MIN, 'slight oversqueeze holds at min');

const snapped = resolveLeftDrag(LEFT_SIDEBAR_COLLAPSE_THRESHOLD, false, 220);
ok(snapped.collapsed && snapped.width === 220, 'hard squeeze snaps to collapsed and keeps prior width');

// Dragging out of collapsed rail expands again once past threshold.
const stillCollapsed = resolveLeftDrag(LEFT_SIDEBAR_EXPAND_THRESHOLD - 1, true, 220);
ok(stillCollapsed.collapsed && stillCollapsed.width === 220, 'small outward drag stays collapsed');

const expanded = resolveLeftDrag(LEFT_SIDEBAR_EXPAND_THRESHOLD, true, 220);
ok(!expanded.collapsed && expanded.width === LEFT_SIDEBAR_MIN, 'outward drag past threshold expands');

// Right sidebar clamps conservatively and respects responsive xl/md maxima.
ok(rightSidebarMax(1440) === RIGHT_SIDEBAR_MAX_XL, 'xl viewport gets xl max');
ok(rightSidebarMax(1024) === RIGHT_SIDEBAR_MAX_MD, 'md viewport gets md max');
ok(clampRightWidth(500, RIGHT_SIDEBAR_MAX_XL) === RIGHT_SIDEBAR_MAX_XL, 'right clamps to xl max');
ok(clampRightWidth(400, RIGHT_SIDEBAR_MAX_MD) === RIGHT_SIDEBAR_MAX_MD, 'right clamps to md max');
ok(clampRightWidth(200, RIGHT_SIDEBAR_MAX_XL) === RIGHT_SIDEBAR_MIN, 'right clamps to conservative min');

// Floating side panels.
ok(clampSidePanelWidth(400) === SIDE_PANEL_MAX, 'side panel clamps to max');
ok(clampSidePanelWidth(100) === SIDE_PANEL_MIN, 'side panel clamps to min');
ok(clampSidePanelWidth(290) === 290, 'side panel keeps in-range width');

// Stored width parsing.
ok(parseStoredWidth(null, LEFT_SIDEBAR_MIN, LEFT_SIDEBAR_MAX, LEFT_SIDEBAR_MAX) === LEFT_SIDEBAR_MAX, 'null falls back');
ok(parseStoredWidth('garbage', LEFT_SIDEBAR_MIN, LEFT_SIDEBAR_MAX, LEFT_SIDEBAR_MAX) === LEFT_SIDEBAR_MAX, 'invalid falls back');
ok(parseStoredWidth('205', LEFT_SIDEBAR_MIN, LEFT_SIDEBAR_MAX, LEFT_SIDEBAR_MAX) === 205, 'valid parses');
ok(parseStoredWidth('999', LEFT_SIDEBAR_MIN, LEFT_SIDEBAR_MAX, LEFT_SIDEBAR_MAX) === LEFT_SIDEBAR_MAX, 'oversized clamps');

console.log('ok');

<script lang="ts">
	import { setSidePanelWidth, ui } from '$lib/player.svelte';
	import { SIDE_PANEL_MAX, SIDE_PANEL_MIN } from '$lib/sidebar-resize';
	import { t } from '$lib/i18n.svelte';

	let resizing = $state(false);
	let startX = 0;
	let startW = SIDE_PANEL_MAX;

	function onPointerDown(e: PointerEvent) {
		if (e.button !== 0) return;
		e.preventDefault();
		e.stopPropagation();
		(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
		startX = e.clientX;
		startW = ui.sidePanelWidth;
		resizing = true;
	}

	function onPointerMove(e: PointerEvent) {
		if (!resizing) return;
		setSidePanelWidth(startW + (startX - e.clientX));
	}

	function onPointerEnd(e: PointerEvent) {
		if (!resizing) return;
		resizing = false;
		const el = e.currentTarget as HTMLElement;
		if (el.hasPointerCapture(e.pointerId)) el.releasePointerCapture(e.pointerId);
	}

	function onKeyDown(e: KeyboardEvent) {
		if (e.key === 'ArrowLeft') {
			e.preventDefault();
			setSidePanelWidth(ui.sidePanelWidth + 8);
		} else if (e.key === 'ArrowRight') {
			e.preventDefault();
			setSidePanelWidth(ui.sidePanelWidth - 8);
		} else if (e.key === 'Home') {
			e.preventDefault();
			setSidePanelWidth(SIDE_PANEL_MIN);
		} else if (e.key === 'End') {
			e.preventDefault();
			setSidePanelWidth(SIDE_PANEL_MAX);
		}
	}
</script>

<!-- Draggable left border for floating side panels (Queue / Lyrics / Comments) on lg+. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
	role="separator"
	aria-orientation="vertical"
	aria-label={t('a11y.resize_panel')}
	aria-valuenow={ui.sidePanelWidth}
	aria-valuemin={SIDE_PANEL_MIN}
	aria-valuemax={SIDE_PANEL_MAX}
	tabindex="0"
	onpointerdown={onPointerDown}
	onpointermove={onPointerMove}
	onpointerup={onPointerEnd}
	onpointercancel={onPointerEnd}
	ondblclick={() => setSidePanelWidth(SIDE_PANEL_MAX)}
	onkeydown={onKeyDown}
	class="group/resize absolute inset-y-0 -left-1 z-20 hidden w-2 cursor-col-resize select-none lg:block"
>
	<span
		class="pointer-events-none absolute inset-y-0 left-1/2 w-0.5 -translate-x-1/2 transition-colors {resizing
			? 'bg-primary'
			: 'bg-transparent group-hover/resize:bg-primary/60'}"
	></span>
</div>

<script lang="ts">
	import { Dialog as DialogPrimitive } from "bits-ui";
	import { cn } from "$lib/utils.js";
	import { windowCorners } from "$lib/win.svelte";
	import { ui } from "$lib/player.svelte";

	let {
		ref = $bindable(null),
		class: className,
		stacked = false,
		...restProps
	}: DialogPrimitive.OverlayProps & { stacked?: boolean } = $props();
</script>

<!-- No backdrop-filter: at 80% black the blur was barely visible, and a full-window one is re-run
     every time anything under it repaints, four times a second while a song plays (#341).
     z-[49], one under the titlebar's z-50, so the window stays draggable and closable (#427).
     A dialog opened over another one (`stacked`) has to cover that one's z-50 layer, so its
     backdrop sits at z-50 too and starts below the titlebar instead, lighter since the page under
     it is already dimmed. -->
<DialogPrimitive.Overlay
	bind:ref
	data-slot="dialog-overlay"
	class={cn(
		"data-open:animate-in data-closed:animate-out data-closed:fade-out-0 data-open:fade-in-0 duration-100 fixed isolate",
		stacked
			? ["z-50 bg-black/60 inset-x-0 bottom-0", ui.theaterOpen ? "top-0" : "top-9", windowCorners() && "rounded-b-[12px]"]
			: ["z-[49] bg-black/80 inset-0", windowCorners()],
		className
	)}
	{...restProps}
/>

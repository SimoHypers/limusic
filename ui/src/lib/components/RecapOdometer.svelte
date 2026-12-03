<script lang="ts">
	// The Recap's minutes, rolling into place like a counter: each digit is a strip of 0-9 twice over
	// that slides up to its digit, the right-hand ones spinning longest. A transition that ends, on
	// a handful of small elements. `run` flips it from zero to the value.
	let { value, tag, run }: { value: number; tag: string; run: boolean } = $props();
	const text = $derived(new Intl.NumberFormat(tag).format(value));
</script>

<span class="inline-flex leading-none" aria-label={text} role="img">
	{#each [...text] as ch, i (i)}
		{#if /\d/.test(ch)}
			<span class="relative inline-block h-[1em] overflow-hidden" aria-hidden="true">
				<span
					class="block"
					style="translate:0 {run ? -(10 + Number(ch)) : 0}em;transition:translate {1500 + i * 140}ms cubic-bezier(0.12, 0.8, 0.2, 1) {i * 50}ms"
				>
					{#each Array(20) as _, k (k)}<span class="block h-[1em]">{k % 10}</span>{/each}
				</span>
			</span>
		{:else}
			<span aria-hidden="true">{ch}</span>
		{/if}
	{/each}
</span>

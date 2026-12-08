<script lang="ts">
	// "Share with <device>?": asked once per linked device, the first time it says hello with sync
	// (src-tauri/src/devicelink/sync.rs), wherever the app is. Closing it is a no; each device card
	// on Devices has the switch to change the answer.
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { SmartPhone01Icon } from '@hugeicons/core-free-icons';
	import * as AlertDialog from '$lib/components/ui/alert-dialog';
	import { linkSetSharing } from '$lib/api';
	import { link } from '$lib/link.svelte';
	import { toast } from '$lib/player.svelte';
	import { t } from '$lib/i18n.svelte';

	// Kept while the dialog animates out, so the name doesn't blank under it.
	let name = $state('');
	$effect(() => {
		if (link.prompt) name = link.prompt.name;
	});

	function answer(on: boolean) {
		const asked = link.prompt;
		if (!asked) return;
		link.prompt = null;
		linkSetSharing(asked.id, on).catch((e) => toast.error(String(e)));
	}
</script>

<AlertDialog.Root bind:open={() => !!link.prompt, (open) => !open && answer(false)}>
	<AlertDialog.Content>
		<AlertDialog.Header>
			<AlertDialog.Media class="text-muted-foreground">
				<HugeiconsIcon icon={SmartPhone01Icon} />
			</AlertDialog.Media>
			<AlertDialog.Title>{t('settings.devices.share_title', { name })}</AlertDialog.Title>
			<AlertDialog.Description>{t('settings.devices.share_message', { name })}</AlertDialog.Description>
		</AlertDialog.Header>
		<AlertDialog.Footer>
			<AlertDialog.Cancel onclick={() => answer(false)}>
				{t('settings.devices.share_not_now')}
			</AlertDialog.Cancel>
			<AlertDialog.Action onclick={() => answer(true)}>{t('settings.devices.share_yes')}</AlertDialog.Action>
		</AlertDialog.Footer>
	</AlertDialog.Content>
</AlertDialog.Root>

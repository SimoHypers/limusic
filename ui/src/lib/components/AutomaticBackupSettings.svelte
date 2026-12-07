<script lang="ts">
	import { onMount } from 'svelte';
	import { open } from '@tauri-apps/plugin-dialog';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { Switch } from '$lib/components/ui/switch';
	import * as Select from '$lib/components/ui/select';
	import * as api from '$lib/api';
	import { t } from '$lib/i18n.svelte';
	import { readWebPrefs } from '$lib/webprefs';

	const HOURS = { hours: 1, days: 24, weeks: 168 } as const;
	type Unit = keyof typeof HOURS;
	const units = ['hours', 'days', 'weeks'] as const;

	let status = $state<api.AutomaticBackupStatus>();
	let enabled = $state(false);
	let folder = $state('');
	let amount = $state<number | undefined>(1);
	let unit = $state<Unit>('days');
	let saving = $state(false);
	let error = $state('');
	const max = $derived(Math.floor(8760 / HOURS[unit]));

	function apply(schedule: api.AutomaticBackupSchedule) {
		enabled = schedule.enabled;
		folder = schedule.folder;
		unit = schedule.intervalHours % 168 === 0 ? 'weeks' : schedule.intervalHours % 24 === 0 ? 'days' : 'hours';
		amount = schedule.intervalHours / HOURS[unit];
	}

	async function refresh() {
		try {
			const next = await api.autoBackupStatus();
			if (!status) {
				error = '';
				apply(next.schedule);
			}
			status = next;
		} catch {
			if (!status) error = t('settings.data.auto_backup_load_failed');
		}
	}

	onMount(() => {
		void refresh();
		const timer = setInterval(() => {
			if (!saving) void refresh();
		}, 15_000);
		return () => clearInterval(timer);
	});

	async function chooseFolder() {
		try {
			const chosen = await open({ directory: true, multiple: false });
			if (chosen) folder = chosen;
		} catch (cause) {
			error = t('settings.data.auto_backup_save_failed', { error: String(cause) });
		}
	}

	async function saveSchedule() {
		if (!status) return;
		const interval = enabled ? (amount ?? 0) : status.schedule.intervalHours;
		if (enabled && (!Number.isInteger(interval) || interval < 1 || interval > max)) {
			error = t('settings.data.auto_backup_invalid_interval', { max });
			return;
		}
		saving = true;
		error = '';
		try {
			await api.setAutoBackup({
				enabled,
				folder,
				intervalHours: enabled ? interval * HOURS[unit] : interval
			});
			if (enabled) await api.runAutoBackup(readWebPrefs());
			await refresh();
		} catch (cause) {
			error = t('settings.data.auto_backup_save_failed', { error: String(cause) });
		} finally {
			saving = false;
		}
	}
</script>

<div data-setting-row class="space-y-3 px-4 py-3.5">
	<div class="flex items-start justify-between gap-4">
		<div>
			<p class="text-sm font-medium">{t('settings.data.auto_backup')}</p>
			<p class="mt-1 text-xs text-muted-foreground">{t('settings.data.auto_backup_hint')}</p>
		</div>
		<Switch
			aria-label={t('settings.data.auto_backup_enable')}
			checked={enabled}
			disabled={!status || saving}
			onCheckedChange={(checked) => (enabled = checked)}
		/>
	</div>
	{#if status}
		{#if enabled}
			<div class="flex flex-wrap items-center gap-2">
				<label for="automatic-backup-interval" class="text-xs">{t('settings.data.auto_backup_interval')}</label>
				<Input
					id="automatic-backup-interval"
					class="h-8 w-20"
					type="number"
					min={1}
					{max}
					step={1}
					disabled={saving}
					bind:value={amount}
				/>
				<Select.Root
					type="single"
					value={unit}
					onValueChange={(value) => {
						if (value === 'hours' || value === 'days' || value === 'weeks') unit = value;
					}}
					disabled={saving}
				>
					<Select.Trigger class="h-8 w-24" aria-label={t('settings.data.auto_backup_unit')}>
						{t(`settings.data.auto_backup_${unit}`)}
					</Select.Trigger>
					<Select.Content>
						{#each units as option (option)}
							{@const label = t(`settings.data.auto_backup_${option}`)}
							<Select.Item value={option} {label}>{label}</Select.Item>
						{/each}
					</Select.Content>
				</Select.Root>
			</div>
			<div class="flex flex-wrap items-center gap-2">
				<Button variant="outline" size="xs" disabled={saving} onclick={chooseFolder}>
					{t('settings.data.auto_backup_folder')}
				</Button>
				{#if folder}<span class="min-w-0 break-all text-xs text-muted-foreground">{folder}</span>{/if}
			</div>
		{/if}
		<Button size="xs" disabled={saving || (enabled && !folder)} onclick={saveSchedule}>
			{t('settings.data.auto_backup_save')}
		</Button>
		{#if status.error && status.schedule.enabled}
			<p class="break-words text-xs text-destructive" role="status">
				{t('settings.data.auto_backup_failed', { error: status.error })}
			</p>
		{/if}
		{#if status.lastSuccess !== null}
			<p class="text-xs text-muted-foreground" role="status">
				{t('settings.data.auto_backup_last', { date: new Date(status.lastSuccess * 1000).toLocaleString() })}
			</p>
		{:else if status.schedule.enabled && !status.error}
			<p class="text-xs text-muted-foreground" role="status">{t('settings.data.auto_backup_pending')}</p>
		{/if}
	{/if}
	{#if error}
		<p class="break-words text-xs text-destructive" role="alert">{error}</p>
	{/if}
</div>

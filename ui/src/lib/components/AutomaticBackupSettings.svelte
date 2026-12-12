<script lang="ts">
	import { onMount } from 'svelte';
	import { open } from '@tauri-apps/plugin-dialog';
	import { listen } from '@tauri-apps/api/event';
	import { Button } from '$lib/components/ui/button';
	import { Switch } from '$lib/components/ui/switch';
	import * as Select from '$lib/components/ui/select';
	import * as api from '$lib/api';
	import { t } from '$lib/i18n.svelte';
	import { backupInterval, HOURS, units, type Unit } from '$lib/backup-interval';
	import { syncBackupWebPrefs } from '$lib/automatic-backup';

	// Every change applies at once, like the rest of Settings: the fields mirror the saved schedule
	// and fall back to it whenever a save fails.
	let status = $state<api.AutomaticBackupStatus>();
	let enabled = $state(false);
	let amount = $state(1);
	let unit = $state<Unit>('days');
	let saving = $state(false);
	let error = $state('');

	function showSaved(schedule: api.AutomaticBackupSchedule) {
		enabled = schedule.enabled;
		({ amount, unit } = backupInterval(schedule.intervalHours));
	}

	async function refresh() {
		try {
			const next = await api.autoBackupStatus();
			// A status event arrives after every run; only a changed schedule resets the fields, so
			// one mid-edit keeps what is being typed.
			const old = status?.schedule;
			if (
				!old ||
				old.enabled !== next.schedule.enabled ||
				old.intervalHours !== next.schedule.intervalHours
			) {
				showSaved(next.schedule);
			}
			status = next;
		} catch {
			if (!status) error = t('settings.data.auto_backup_load_failed');
		}
	}

	onMount(() => {
		const listener = listen('auto-backup-status', () => void refresh());
		void refresh();
		return () => void listener.then((unlisten) => unlisten());
	});

	async function save(patch: Partial<api.AutomaticBackupSchedule>) {
		if (!status) return;
		const next = { ...status.schedule, ...patch };
		saving = true;
		error = '';
		try {
			// Cache the preferences first: turning backups on can run one straight away.
			if (next.enabled) await syncBackupWebPrefs(status.pausedForRestore);
			await api.setAutoBackup(next);
		} catch (cause) {
			error = t('settings.data.auto_backup_save_failed', { error: String(cause) });
		}
		saving = false;
		await refresh();
		if (status) showSaved(status.schedule);
	}

	async function pickFolder(): Promise<string | null> {
		try {
			const chosen = await open({ directory: true, multiple: false });
			return typeof chosen === 'string' ? chosen : null;
		} catch (cause) {
			error = t('settings.data.auto_backup_save_failed', { error: String(cause) });
			return null;
		}
	}

	async function toggle(on: boolean) {
		if (on && !status?.schedule.folder) {
			// Nothing to back up into yet: turning on starts with the folder.
			const folder = await pickFolder();
			if (!folder) {
				enabled = false;
				return;
			}
			return save({ enabled: true, folder });
		}
		await save({ enabled: on });
	}

	async function changeFolder() {
		const folder = await pickFolder();
		if (folder && folder !== status?.schedule.folder) await save({ folder });
	}

	function commitInterval() {
		if (!status) return;
		const max = Math.floor(8760 / HOURS[unit]);
		if (!Number.isInteger(amount) || amount < 1 || amount > max) {
			error = t('settings.data.auto_backup_invalid_interval', { max });
			showSaved(status.schedule);
			return;
		}
		const intervalHours = amount * HOURS[unit];
		if (intervalHours !== status.schedule.intervalHours) void save({ intervalHours });
	}
</script>

<div data-setting-row class="px-4 py-3.5">
	<div class="flex items-start justify-between gap-6">
		<div class="min-w-0">
			<span class="text-sm font-medium">{t('settings.data.auto_backup')}</span>
			<p class="mt-1 max-w-prose text-xs leading-relaxed text-muted-foreground">
				{t('settings.data.auto_backup_hint')}
			</p>
		</div>
		<Switch
			class="shrink-0"
			aria-label={t('settings.data.auto_backup_enable')}
			bind:checked={enabled}
			disabled={!status || saving}
			onCheckedChange={toggle}
		/>
	</div>
	{#if status?.schedule.enabled}
		<div class="mt-3 space-y-2 text-xs">
			<div class="flex flex-wrap items-center gap-2">
				<label for="automatic-backup-interval">{t('settings.data.auto_backup_interval')}</label>
				<input
					id="automatic-backup-interval"
					class="w-12 border-b border-border bg-transparent px-0.5 py-0.5 text-center tabular-nums outline-none focus:border-primary"
					type="number"
					min={1}
					max={Math.floor(8760 / HOURS[unit])}
					step={1}
					disabled={saving}
					bind:value={amount}
					onchange={commitInterval}
				/>
				<Select.Root
					type="single"
					value={unit}
					onValueChange={(value) => {
						unit = value as Unit;
						commitInterval();
					}}
					disabled={saving}
				>
					<Select.Trigger size="sm" class="w-24" aria-label={t('settings.data.auto_backup_unit')}>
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
			<div class="flex items-center gap-2">
				<span class="min-w-0 break-all text-muted-foreground">{status.schedule.folder}</span>
				<Button variant="outline" size="xs" class="shrink-0" disabled={saving} onclick={changeFolder}>
					{t('settings.data.auto_backup_folder')}
				</Button>
			</div>
			<p class="text-muted-foreground">
				{t('settings.data.auto_backup_retention', { count: status.retainedBackups })}
			</p>
			{#if status.error}
				<p class="break-words text-destructive" role="status">
					{t('settings.data.auto_backup_failed', { error: status.error })}
				</p>
			{/if}
			{#if status.pausedForRestore}
				<p class="text-muted-foreground" role="status">{t('settings.data.auto_backup_paused')}</p>
			{:else if status.lastSuccess !== null}
				<p class="text-muted-foreground" role="status">
					{t('settings.data.auto_backup_last', {
						date: new Date(status.lastSuccess * 1000).toLocaleString()
					})}
				</p>
			{:else if !status.error}
				<p class="text-muted-foreground" role="status">{t('settings.data.auto_backup_pending')}</p>
			{/if}
		</div>
	{/if}
	{#if error}
		<p class="mt-2 break-words text-xs text-destructive" role="alert">{error}</p>
	{/if}
</div>

<script lang="ts">
	// Backup and restore (backup.rs): pick what goes into the file, or what comes back out of one.
	// Both directions show the same five sections, because the interesting question is the same:
	// which of these, and credentials say so out loud before anything is written or overwritten.
	import { Checkbox } from 'bits-ui';
	import { open as openFile } from '@tauri-apps/plugin-dialog';
	import { relaunch } from '@tauri-apps/plugin-process';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import {
		Alert02Icon,
		DatabaseExportIcon,
		DatabaseRestoreIcon,
		File01Icon,
		FolderOpenIcon,
		HistoryIcon,
		Key01Icon,
		Link01Icon,
		PlaylistIcon,
		Refresh01Icon,
		Settings02Icon,
		Tick02Icon
	} from '@hugeicons/core-free-icons';
	import * as Dialog from '$lib/components/ui/dialog';
	import { Button } from '$lib/components/ui/button';
	import * as api from '$lib/api';
	import { toast, ui } from '$lib/player.svelte';
	import { t, type TranslationKey } from '$lib/i18n.svelte';
	import { readWebPrefs, writeWebPrefs } from '$lib/webprefs';
	import { syncBackupWebPrefs } from '$lib/automatic-backup';

	const KINDS = ['settings', 'playlists', 'history', 'connections', 'credentials'] as const;
	type Kind = (typeof KINDS)[number];
	const ICONS = {
		settings: Settings02Icon,
		playlists: PlaylistIcon,
		history: HistoryIcon,
		connections: Link01Icon,
		credentials: Key01Icon
	};
	const LABEL = 'mb-2 px-1 text-[11px] font-semibold uppercase tracking-[0.08em] text-muted-foreground';

	const today = () => new Date().toISOString().slice(0, 10);

	let manifest = $state<api.BackupManifest | null>(null);
	let path = $state('');
	let picked = $state<Kind[]>([]);
	let busy = $state(false);
	let openings = 0;

	const mode = $derived(ui.backupMode);
	const open = $derived(ui.backupMode !== null);
	const restoring = $derived(mode === 'restore');
	const fileName = $derived(path.split(/[\\/]/).pop() ?? '');
	const madeOn = $derived(
		manifest
			? new Date(manifest.exported_at * 1000).toLocaleDateString(undefined, { dateStyle: 'medium' })
			: ''
	);

	function count(kind: Kind): number {
		const c = manifest?.counts;
		if (!c) return 0;
		if (kind === 'settings') return c.settings + c.web;
		if (kind === 'playlists') return c.playlists;
		if (kind === 'history') return c.plays;
		if (kind === 'connections') return c.connections;
		return c.credentials + c.accounts;
	}

	/** The unit under a section's count, singular for exactly one. */
	const unit = (kind: Kind, n: number) =>
		t(`backup.unit_${kind}${n === 1 ? '_one' : ''}` as TranslationKey);

	function reset() {
		openings++;
		manifest = null;
		path = '';
		picked = [];
		busy = false;
	}

	/** Everything the file or this install has, less credentials, which are only ever opted into. */
	const defaults = (m: api.BackupManifest) =>
		KINDS.filter((k) => m.present.includes(k) && k !== 'credentials');

	// Opening reads the live counts for an export, and waits for a file to be picked for a restore.
	$effect(() => {
		if (!open) {
			reset();
			return;
		}
		if (mode !== 'export' || manifest) return;
		// Closed (or closed and opened again) while the counts were on their way: only the latest
		// opening may use them, or a late answer would reset the ticks someone has already changed.
		const opening = ++openings;
		api
			.backupLive(JSON.stringify(readWebPrefs()))
			.then((m) => {
				if (opening !== openings || ui.backupMode !== 'export') return;
				manifest = m;
				picked = defaults(m);
			})
			.catch((e) => {
				if (opening !== openings) return;
				toast.error(String(e));
				ui.backupMode = null;
			});
	});

	async function chooseFile() {
		const chosen = await openFile({
			multiple: false,
			directory: false,
			filters: [{ name: t('backup.file_filter'), extensions: ['json'] }]
		});
		if (typeof chosen !== 'string') return;
		busy = true;
		try {
			const m = await api.backupManifest(chosen);
			manifest = m;
			path = chosen;
			picked = defaults(m);
		} catch (e) {
			toast.error(errorText(String(e)));
		} finally {
			busy = false;
		}
	}

	function errorText(code: string) {
		if (code === 'bad_format' || code === 'unreadable') return t('backup.error_bad_file');
		if (code === 'too_new') return t('backup.error_too_new');
		return code;
	}

	function toggle(kind: Kind, on: boolean) {
		picked = on ? [...picked, kind] : picked.filter((k) => k !== kind);
	}

	async function run() {
		if (!picked.length || busy) return;
		busy = true;
		try {
			if (mode === 'export') {
				const name = `limusic-backup-${today()}.json`;
				const wrote = await api.backupExport(
					picked,
					JSON.stringify(readWebPrefs()),
					name,
					t('backup.file_filter')
				);
				if (!wrote) return;
				ui.backupMode = null;
				toast.success(t('backup.export_done'));
				return;
			}
			const restored = await api.backupRestore(path, picked);
			// The file's preferences, not a merge with these: a key it lacks goes back to its default.
			if (restored.web) {
				writeWebPrefs(restored.web);
				try {
					await syncBackupWebPrefs(true);
				} catch (error) {
					console.error('Could not cache restored web preferences', error);
				}
			}
			ui.backupMode = null;
			toast.success(t('backup.restore_done'));
			// Rust read most of a restore once, at startup: the cookie, the scrobbler's key, the
			// Discord card, the scrobble rules, the Shortcuts, autostart, the Listen Together options
			// and the proxy. Starting again is what makes every one of them read the restored rows.
			await relaunch();
		} catch (e) {
			toast.error(errorText(String(e)));
		} finally {
			busy = false;
		}
	}

	function switched(o: boolean) {
		if (!o && !busy) ui.backupMode = null;
	}
</script>

{#snippet card(kind: Kind)}
	{@const present = manifest?.present.includes(kind) ?? false}
	{@const n = count(kind)}
	{@const danger = kind === 'credentials'}
	<!-- The whole card is the checkbox: one target, the name and hint are its label. Ticked shows as
	     a tint, not a coloured outline: a bright 1px border reads thinner on the rounded corners
	     than on the straight edges. -->
	<Checkbox.Root
		checked={picked.includes(kind)}
		onCheckedChange={(v) => toggle(kind, v)}
		disabled={!present || busy}
		class="group flex w-full cursor-pointer items-center gap-3 rounded-xl border px-3.5 py-3 text-left outline-none transition-colors hover:border-foreground/25 focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default disabled:hover:border-border {danger
			? 'data-checked:bg-destructive/10'
			: 'data-checked:bg-primary/10'}"
	>
		<span
			class="flex size-9 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground transition-colors group-disabled:opacity-50 {danger
				? 'group-data-checked:bg-destructive/12 group-data-checked:text-destructive'
				: 'group-data-checked:bg-primary/12 group-data-checked:text-primary'}"
		>
			<HugeiconsIcon icon={ICONS[kind]} class="size-[18px]" />
		</span>
		<span class="min-w-0 flex-1 group-disabled:opacity-50">
			<span class="block text-sm font-medium">{t(`backup.kind_${kind}`)}</span>
			<span class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">
				{t(`backup.kind_${kind}_hint`)}
			</span>
		</span>
		<span class="w-20 shrink-0 text-right">
			{#if !manifest}
				<span class="ml-auto block h-6 w-10 animate-pulse rounded-md bg-muted"></span>
			{:else if present}
				<span class="block text-lg font-semibold leading-6 tabular-nums">{n.toLocaleString()}</span>
				<span class="block text-[11px] leading-4 text-muted-foreground">{unit(kind, n)}</span>
			{:else}
				<span class="block text-[11px] leading-4 text-muted-foreground">
					{t('backup.not_in_file')}
				</span>
			{/if}
		</span>
		<span
			class="flex size-4 shrink-0 items-center justify-center rounded-[5px] border border-input transition-colors group-disabled:opacity-40 {danger
				? 'text-destructive group-data-checked:border-destructive group-data-checked:bg-destructive/15'
				: 'text-primary-foreground group-data-checked:border-primary group-data-checked:bg-primary'}"
			aria-hidden="true"
		>
			{#if picked.includes(kind)}<HugeiconsIcon icon={Tick02Icon} class="size-3" />{/if}
		</span>
	</Checkbox.Root>
{/snippet}

<Dialog.Root {open} onOpenChange={switched}>
	<Dialog.Content stacked class="flex max-h-[85dvh] flex-col gap-0 overflow-hidden p-0 sm:max-w-lg">
		<div class="flex items-start gap-3 px-6 pb-4 pr-14 pt-6">
			<div
				class="flex size-10 shrink-0 items-center justify-center rounded-xl bg-primary/10 text-primary"
			>
				<HugeiconsIcon
					icon={restoring ? DatabaseRestoreIcon : DatabaseExportIcon}
					class="size-5"
				/>
			</div>
			<div class="min-w-0">
				<Dialog.Title class="font-heading text-base font-semibold">
					{restoring ? t('backup.restore_title') : t('backup.export_title')}
				</Dialog.Title>
				<Dialog.Description class="text-xs leading-relaxed text-muted-foreground">
					{restoring ? t('backup.restore_desc') : t('backup.export_desc')}
				</Dialog.Description>
			</div>
		</div>

		<div class="min-h-0 flex-1 overflow-y-auto px-6 pb-5">
			{#if restoring && !manifest}
				<!-- Nothing to show until there is a file, so the file is the whole body. -->
				<button
					type="button"
					class="flex w-full cursor-pointer flex-col items-center gap-3 rounded-xl border border-dashed px-6 py-10 text-center outline-none transition-colors hover:border-foreground/30 hover:bg-muted/40 focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default"
					onclick={chooseFile}
					disabled={busy}
				>
					<span
						class="flex size-12 items-center justify-center rounded-2xl bg-muted text-muted-foreground"
					>
						<HugeiconsIcon icon={FolderOpenIcon} class="size-6" />
					</span>
					<span class="text-sm font-medium">
						{busy ? t('common.loading') : t('backup.choose_file')}
					</span>
					<span class="max-w-xs text-xs leading-relaxed text-muted-foreground">
						{t('backup.choose_file_hint')}
					</span>
				</button>
			{:else}
				{#if restoring && manifest}
					<!-- Which file this is, before anything in it is trusted with this install. -->
					<div class="mb-5 flex items-center gap-3 rounded-xl bg-muted/50 px-3.5 py-3">
						<HugeiconsIcon icon={File01Icon} class="size-5 shrink-0 text-muted-foreground" />
						<span class="min-w-0 flex-1">
							<span class="block truncate text-sm font-medium" title={path}>{fileName}</span>
							<span class="block text-xs text-muted-foreground">
								{t('backup.file_made', { version: manifest.app_version, date: madeOn })}
							</span>
						</span>
						<Button variant="ghost" size="sm" onclick={chooseFile} disabled={busy}>
							{t('backup.change_file')}
						</Button>
					</div>
				{/if}

				<h3 class={LABEL}>{t('backup.group_data')}</h3>
				<div class="grid gap-2">
					{#each KINDS.slice(0, 4) as kind (kind)}{@render card(kind)}{/each}
				</div>

				<h3 class="{LABEL} mt-5">{t('backup.group_sign_in')}</h3>
				{@render card('credentials')}
				{#if picked.includes('credentials')}
					<p class="mt-2 flex gap-2 px-1 text-xs leading-relaxed text-destructive" role="alert">
						<HugeiconsIcon icon={Alert02Icon} class="mt-px size-4 shrink-0" />
						{restoring ? t('backup.warn_credentials_restore') : t('backup.warn_credentials')}
					</p>
				{/if}

				{#if restoring}
					<ul class="mt-5 grid gap-2.5 text-xs leading-relaxed text-muted-foreground">
						<li class="flex gap-2.5">
							<HugeiconsIcon icon={DatabaseRestoreIcon} class="mt-px size-4 shrink-0" />
							{t('backup.warn_replace')}
						</li>
						<li class="flex gap-2.5">
							<HugeiconsIcon icon={Refresh01Icon} class="mt-px size-4 shrink-0" />
							{t('backup.restart_note')}
						</li>
					</ul>
				{/if}
			{/if}
		</div>

		<div class="flex items-center gap-2 border-t px-6 py-4">
			<span class="flex-1 text-xs tabular-nums text-muted-foreground">
				{#if manifest}{t('backup.picked', { n: picked.length, total: manifest.present.length })}{/if}
			</span>
			<Button variant="ghost" size="sm" onclick={() => (ui.backupMode = null)} disabled={busy}>
				{t('common.cancel')}
			</Button>
			<Button
				size="sm"
				variant={restoring && picked.includes('credentials') ? 'destructive' : 'default'}
				onclick={run}
				disabled={busy || !manifest || !picked.length}
			>
				<HugeiconsIcon icon={restoring ? DatabaseRestoreIcon : DatabaseExportIcon} class="size-4" />
				{restoring ? t('backup.restore_action') : t('backup.export_action')}
			</Button>
		</div>
	</Dialog.Content>
</Dialog.Root>

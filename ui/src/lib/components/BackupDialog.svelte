<script lang="ts">
	// Backup and restore (backup.rs): pick what goes into the file, or what comes back out of one.
	// Both directions show the same five sections, because the interesting question is the same:
	// which of these, and credentials say so out loud before anything is written or overwritten.
	import { open as openFile } from '@tauri-apps/plugin-dialog';
	import { HugeiconsIcon } from '@hugeicons/svelte';
	import { Alert02Icon, Download04Icon, Upload04Icon } from '@hugeicons/core-free-icons';
	import * as Dialog from '$lib/components/ui/dialog';
	import { Button } from '$lib/components/ui/button';
	import { Checkbox } from '$lib/components/ui/checkbox';
	import * as api from '$lib/api';
	import { toast, ui } from '$lib/player.svelte';
	import { t } from '$lib/i18n.svelte';

	const KINDS = ['settings', 'playlists', 'history', 'connections', 'credentials'] as const;
	type Kind = (typeof KINDS)[number];

	/** What the webview itself holds: the theme, the appearance, the Shortcuts grid and the rest.
	 *  Only this side can read it, so Rust is handed it as it is. */
	const webPreferences = (): Record<string, string> => {
		const out: Record<string, string> = {};
		for (let i = 0; i < localStorage.length; i++) {
			const key = localStorage.key(i);
			if (key) out[key] = localStorage.getItem(key) ?? '';
		}
		return out;
	};

	const today = () => new Date().toISOString().slice(0, 10);

	let manifest = $state<api.BackupManifest | null>(null);
	let path = $state('');
	let picked = $state<Kind[]>([]);
	let busy = $state(false);

	const mode = $derived(ui.backupMode);
	const open = $derived(ui.backupMode !== null);
	/** Credentials are the one section that starts unticked: they are the reason this dialog warns. */
	const hasCredentials = $derived(picked.includes('credentials'));

	function reset() {
		manifest = null;
		path = '';
		picked = [];
		busy = false;
	}

	// Opening reads the live counts for an export, and waits for a file to be picked for a restore.
	$effect(() => {
		if (!open) {
			reset();
			return;
		}
		if (mode !== 'export' || manifest) return;
		api
			.backupLive(JSON.stringify(webPreferences()))
			.then((m) => {
				// Closed while the counts were on their way: drop them rather than leave them for the
				// next open, which would then show yesterday's numbers.
				if (ui.backupMode !== 'export') return;
				manifest = m;
				picked = KINDS.filter((k) => m.present.includes(k) && k !== 'credentials');
			})
			.catch((e) => {
				toast.error(String(e));
				ui.backupMode = null;
			});
	});

	async function chooseFile() {
		const chosen = await openFile({
			multiple: false,
			directory: false,
			filters: [{ name: 'Limusic backup', extensions: ['json'] }]
		});
		if (typeof chosen !== 'string') return;
		busy = true;
		try {
			const m = await api.backupManifest(chosen);
			manifest = m;
			path = chosen;
			picked = KINDS.filter((k) => m.present.includes(k) && k !== 'credentials');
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
					JSON.stringify(webPreferences()),
					name
				);
				if (!wrote) return;
				ui.backupMode = null;
				toast.success(t('backup.export_done'));
				return;
			}
			const restored = await api.backupRestore(path, picked);
			for (const [key, value] of Object.entries(restored.web)) localStorage.setItem(key, value);
			ui.backupMode = null;
			toast.success(t('backup.restore_done'));
			// Every page was loaded from what was just replaced, so the window refetches it all. The
			// connections and credentials above are read by Rust at startup, which is the one thing a
			// reload cannot do: the dialog says so before this point.
			setTimeout(() => location.reload(), 700);
		} catch (e) {
			toast.error(errorText(String(e)));
		} finally {
			busy = false;
		}
	}

	function switched(o: boolean) {
		if (!o) ui.backupMode = null;
	}
</script>

<Dialog.Root {open} onOpenChange={switched}>
	<Dialog.Content class="sm:max-w-lg">
		<Dialog.Header>
			<Dialog.Title>
				{mode === 'restore' ? t('backup.restore_title') : t('backup.export_title')}
			</Dialog.Title>
			<Dialog.Description>
				{mode === 'restore' ? t('backup.restore_desc') : t('backup.export_desc')}
			</Dialog.Description>
		</Dialog.Header>

		{#if manifest === null}
			<div class="flex flex-col items-center gap-3 py-6 text-center">
				{#if busy}
					<p class="text-sm text-muted-foreground">{t('common.loading')}</p>
				{:else}
					<p class="max-w-sm text-xs leading-relaxed text-muted-foreground">
						{t('backup.choose_file_hint')}
					</p>
					<Button class="gap-1.5" onclick={chooseFile}>
						<HugeiconsIcon icon={Upload04Icon} class="h-4 w-4" />
						{t('backup.choose_file')}
					</Button>
				{/if}
			</div>
		{:else}
			<div class="flex flex-col gap-1">
				{#each KINDS as kind (kind)}
					{#if manifest.present.includes(kind)}
						{@const counts = manifest.counts}
						{@const n =
							kind === 'settings'
								? counts.settings + counts.web
								: kind === 'playlists'
									? counts.playlists
									: kind === 'history'
										? counts.plays
										: kind === 'connections'
											? counts.connections
											: counts.credentials + counts.accounts}
						<!-- The credentials row is the one with a warning: it is the only section that
						     carries a way into the person's account. -->
						<label
							class="flex cursor-pointer items-start gap-3 rounded-lg px-1 py-2.5 transition-colors hover:bg-muted/40"
						>
							<Checkbox
								class="mt-0.5"
								checked={picked.includes(kind)}
								onCheckedChange={(v) => toggle(kind, !!v)}
							/>
							<span class="min-w-0 flex-1">
								<span class="flex items-center gap-1.5 text-sm font-medium">
									{kind === 'credentials'
										? t('backup.kind_credentials')
										: kind === 'connections'
											? t('backup.kind_connections')
											: kind === 'history'
												? t('backup.kind_history')
												: kind === 'playlists'
													? t('backup.kind_playlists')
													: t('backup.kind_settings')}
									{#if kind === 'credentials'}
										<HugeiconsIcon icon={Alert02Icon} class="h-4 w-4 text-destructive" />
									{/if}
								</span>
								<span class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">
									{kind === 'credentials'
										? t('backup.kind_credentials_hint')
										: kind === 'connections'
											? t('backup.kind_connections_hint')
											: kind === 'history'
												? t('backup.kind_history_hint')
												: kind === 'playlists'
													? t('backup.kind_playlists_hint')
													: t('backup.kind_settings_hint')}
								</span>
							</span>
							<span class="shrink-0 pt-0.5 text-xs tabular-nums text-muted-foreground">
								{kind === 'playlists'
									? t('backup.count_playlists', {
											n: String(n),
											m: String(counts.playlist_tracks)
										})
									: kind === 'history'
										? t('backup.count_plays', { n: String(n) })
										: kind === 'credentials'
											? t('backup.count_credentials', { n: String(n) })
											: t('backup.count_items', { n: String(n) })}
							</span>
						</label>
					{/if}
				{/each}
			</div>

			{#if hasCredentials}
				<div
					class="mt-2 flex items-start gap-2 rounded-lg bg-destructive/10 px-3 py-2.5 text-xs leading-relaxed text-destructive"
				>
					<HugeiconsIcon icon={Alert02Icon} class="mt-0.5 h-4 w-4 shrink-0" />
					<span>
						{mode === 'restore' ? t('backup.warn_credentials_restore') : t('backup.warn_credentials')}
					</span>
				</div>
			{/if}

			{#if mode === 'restore'}
				<p class="mt-2 text-xs leading-relaxed text-muted-foreground">
					{t('backup.warn_replace')}
					{#if picked.includes('connections') || picked.includes('credentials')}
						{t('backup.warn_restart')}
					{/if}
				</p>
			{/if}

			<div class="mt-4 flex justify-end gap-2">
				<Button variant="outline" onclick={() => (ui.backupMode = null)} disabled={busy}>
					{t('common.cancel')}
				</Button>
				<Button class="gap-1.5" onclick={run} disabled={busy || !picked.length}>
					<HugeiconsIcon
						icon={mode === 'restore' ? Upload04Icon : Download04Icon}
						class="h-4 w-4"
					/>
					{mode === 'restore' ? t('backup.restore_action') : t('backup.export_action')}
				</Button>
			</div>
		{/if}
	</Dialog.Content>
</Dialog.Root>

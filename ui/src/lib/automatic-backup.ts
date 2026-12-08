import { syncAutoBackupWebPrefs } from './api';
import { readStoredWebPrefs } from './webprefs';

let pending = Promise.resolve();

/** Keep IPC writes ordered. Take the snapshot when each write starts so changes made during a
 * previous write are picked up, including the preferences the restore dialog just applied. */
export function syncBackupWebPrefs(restored = false): Promise<void> {
	const write = pending.catch(() => {}).then(() => syncAutoBackupWebPrefs(readStoredWebPrefs(), restored));
	pending = write;
	return write;
}

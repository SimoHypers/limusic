export const HOURS = { hours: 1, days: 24, weeks: 168 } as const;
export const units = ['hours', 'days', 'weeks'] as const;
export type Unit = (typeof units)[number];

export function backupInterval(hours: number): { amount: number; unit: Unit } {
	for (const unit of ['weeks', 'days'] as const) {
		if (hours % HOURS[unit] === 0) return { amount: hours / HOURS[unit], unit };
	}
	return { amount: hours, unit: 'hours' };
}

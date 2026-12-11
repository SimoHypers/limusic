import { backupInterval, type Unit } from './backup-interval.ts';

function expect(hours: number, amount: number, unit: Unit) {
	const actual = backupInterval(hours);
	if (actual.amount !== amount || actual.unit !== unit) {
		throw new Error(`Expected ${hours} hours to display as ${amount} ${unit}`);
	}
}

expect(1, 1, 'hours');
expect(25, 25, 'hours');
expect(48, 2, 'days');
expect(168, 1, 'weeks');
expect(8_760, 365, 'days');
console.log('ok');

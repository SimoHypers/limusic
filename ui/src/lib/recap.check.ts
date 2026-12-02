// Self-check for the Recap's calendar (`recap.ts`), run by `pnpm test`:
//
//     node --experimental-strip-types ui/src/lib/recap.check.ts
//
// Prints "ok" and exits 0, or throws on the first broken invariant.
import {
	backToBack,
	biggestDay,
	burst,
	byHour,
	heatWeeks,
	previewAt,
	listenerType,
	longestRun,
	persona,
	recapYear,
	yearWindow
} from './recap.ts';

function eq<T>(got: T, want: T, what: string): void {
	const [g, w] = [JSON.stringify(got), JSON.stringify(want)];
	if (g !== w) throw new Error(`FAIL: ${what}: got ${g}, want ${w}`);
}

eq(recapYear(new Date(2026, 11, 1)), 2026, 'December looks back on this year');
eq(recapYear(new Date(2027, 0, 31, 23)), 2026, 'January on the year just ended');
eq(recapYear(new Date(2026, 10, 30)), null, 'no Recap in November');

const [since, until] = yearWindow(2026);
eq(new Date(since * 1000).toDateString(), new Date(2026, 0, 1).toDateString(), 'from 1 January');
eq(new Date(until * 1000).toDateString(), new Date(2027, 0, 1).toDateString(), 'to the next one');
eq(new Date(since * 1000).getHours(), 0, 'local midnight');

eq(longestRun([]), 0, 'no days, no streak');
eq(
	longestRun([['2026-02-27', 1], ['2026-02-28', 1], ['2026-03-01', 1], ['2026-03-03', 1]]),
	3,
	'a run across a month end'
);
eq(longestRun([['2026-03-28', 1], ['2026-03-29', 1], ['2026-03-30', 1]]), 3, 'across a clock change');
eq(longestRun([['2026-12-31', 1], ['2027-01-01', 1]]), 2, 'across a year end');

eq(biggestDay([]), null, 'no days');
const big = biggestDay([['2026-05-01', 30], ['2026-05-02', 90], ['2026-05-03', 90]]);
eq([big?.date.getDate(), big?.secs], [2, 90], 'the earlier day wins a tie');

const hours = Array(7 * 24).fill(0);
hours[5 * 24 + 23] = 300; // Friday 23:00
hours[1 * 24 + 2] = 100; // Monday 02:00
hours[3 * 24 + 9] = 200; // Wednesday 09:00
eq(persona(hours)?.part, 'night', 'night runs past midnight');
eq(Math.round((persona(hours)?.share ?? 0) * 100), 67, 'its share of the whole');
eq(persona(Array(168).fill(0)), null, 'nothing heard');
eq([byHour(hours)[23], byHour(hours)[2], byHour(hours).length], [300, 100, 24], 'weekdays folded');

const year = { secs: 1000, plays: 100, songs: 50, topArtistSecs: 100, topSongPlays: 2 };
eq(listenerType({ ...year, topArtistSecs: 300 }), 'loyalist', 'a quarter of the time on one artist');
eq(listenerType({ ...year, topSongPlays: 6 }), 'replayer', 'one song in twenty plays');
eq(listenerType({ ...year, songs: 20 }), 'replayer', 'few songs, many plays each');
eq(listenerType({ ...year, songs: 70 }), 'explorer', 'mostly different songs');
eq(listenerType(year), 'curator', 'a bit of everything');
eq(listenerType({ secs: 0, plays: 0, songs: 0, topArtistSecs: 0, topSongPlays: 0 }), 'curator', 'nothing');

eq(backToBack(3600, '3:45'), 16, 'an hour of a 3:45 song');
eq(backToBack(7200, '1:00:00'), 2, 'hours in the length');
eq([backToBack(3600, null), backToBack(3600, 'live')], [0, 0], 'no length, no count');

eq([previewAt('3:00'), previewAt('1:00'), previewAt(null)], [60, 15, 0], 'a third in, 45 s left');

const star = burst(4, 0.5);
eq(star.split(',').length, 8, 'two corners per spike');
eq(star.startsWith('polygon(50.00% 0.00%'), true, 'the first spike points up');

// The song grid: Sunday-first columns, blanks outside the range, a month named where it starts.
const grid = heatWeeks(
	[['2026-09-29', 2], ['2026-10-01', 5], ['2026-10-14', 1]],
	new Date(2026, 8, 29, 15), // a Tuesday, mid-afternoon: the day counts whole
	new Date(2026, 9, 14, 9)
);
eq(grid.length, 3, 'three weeks touched');
eq(grid[0].days, [null, null, 2, 0, 5, 0, 0], 'the first week opens on Tuesday 29 September');
eq(grid[2].days, [0, 0, 0, 1, null, null, null], 'and the last closes on Wednesday 14 October');
eq(grid[0].month?.getDate(), 1, 'October is named over the week holding its 1st');
eq(grid[1].month, null, 'no name where no month starts');
const march = heatWeeks([], new Date(2026, 2, 1), new Date(2026, 2, 31));
eq(march.flatMap((w) => w.days).filter((n) => n !== null).length, 31, 'every March day once, clock change or not');
eq(heatWeeks([], new Date(2026, 10, 8), new Date(2026, 11, 31))[0].month?.getDate(), 8, 'a first column names its month');
eq(heatWeeks([], new Date(2026, 10, 25), new Date(2026, 11, 31))[0].month, null, 'unless December would sit on it');

console.log('ok');

// The Recap: a look back at one calendar year of the plays counted for the stats page. Rust counts
// (`listening_stats` with an end); this owns the calendar, for the same reason `stats.ts` does.
// Pure, so `recap.check.ts` can pin the edges.
import { DAYPARTS, dayKey, dayparts, type Daypart } from './stats.ts';

/** The year a Recap looks back on: this one in December, the one just ended in January. `null` the
 *  rest of the year, when the stats page shows no way in. */
export function recapYear(now = new Date()): number | null {
	const m = now.getMonth();
	return m === 11 ? now.getFullYear() : m === 0 ? now.getFullYear() - 1 : null;
}

/** localStorage: the last Recap year Home's popup offered (RecapPopup.svelte), or that was opened
 *  from anywhere. Home offers each year's Recap once; the stats banner stays. */
export const RECAP_SEEN_KEY = 'recap_seen';

/** `[since, until)` in unix secs: local midnight on 1 January to the next one. */
export function yearWindow(year: number): [number, number] {
	const at = (y: number) => Math.floor(new Date(y, 0, 1).getTime() / 1000);
	return [at(year), at(year + 1)];
}

const dateOf = (key: string) => {
	const [y, m, d] = key.split('-').map(Number);
	return new Date(y, m - 1, d);
};

/** The longest run of consecutive days in `days` (`[2026-10-17, secs]`, oldest first, only days
 *  with a play), so a streak never reaches outside the year. */
export function longestRun(days: [string, number][]): number {
	let [run, best, last] = [0, 0, null as Date | null];
	for (const [key] of days) {
		const d = dateOf(key);
		// Rounded: a day across a clock change is 23 or 25 hours long.
		run = last && Math.round((d.getTime() - last.getTime()) / 864e5) === 1 ? run + 1 : 1;
		best = Math.max(best, run);
		last = d;
	}
	return best;
}

/** Days with a play the song of the year needs before its slide shows its grid: fewer, and the
 *  grid shows a week's obsession, not a habit. */
export const SONG_DAYS_MIN = 20;

export interface HeatWeek {
	/** Plays per day, Sunday first; `null` outside the range. */
	days: (number | null)[];
	/** The month to name above this column: the one that starts in it. */
	month: Date | null;
}

/** The song of the year's grid, GitHub style: a column per week (Sunday first) from `from` to `to`
 *  (their local days), each cell that day's plays. `days` as Rust sends them, `[2026-10-17, n]`. */
export function heatWeeks(days: [string, number][], from: Date, to: Date): HeatWeek[] {
	const plays = new Map(days);
	const first = new Date(from.getFullYear(), from.getMonth(), from.getDate());
	const last = new Date(to.getFullYear(), to.getMonth(), to.getDate());
	const at = new Date(first.getFullYear(), first.getMonth(), first.getDate() - first.getDay());
	const weeks: HeatWeek[] = [];
	while (at <= last) {
		const week: HeatWeek = { days: [], month: null };
		for (let i = 0; i < 7; i++, at.setDate(at.getDate() + 1)) {
			const inside = at >= first && at <= last;
			week.days.push(inside ? (plays.get(dayKey(at)) ?? 0) : null);
			if (inside && at.getDate() === 1) week.month = new Date(at);
		}
		weeks.push(week);
	}
	// The first column names its month too, unless the next name would sit on top of it.
	if (weeks.length && !weeks[0].month && !weeks.slice(1, 3).some((w) => w.month)) weeks[0].month = first;
	return weeks;
}

/** The day with the most listening; the earlier one on a tie. */
export function biggestDay(days: [string, number][]): { date: Date; secs: number } | null {
	let top: [string, number] | null = null;
	for (const day of days) if (!top || day[1] > top[1]) top = day;
	return top && top[1] > 0 ? { date: dateOf(top[0]), secs: top[1] } : null;
}

/** The part of the day that holds the most listening, with its share of the whole. */
export function persona(hours: number[]): { part: Daypart; from: number; to: number; share: number } | null {
	const parts = dayparts(hours);
	const total = Object.values(parts).reduce((a, b) => a + b, 0);
	if (!total) return null;
	const top = DAYPARTS.reduce((a, b) => (parts[b.key] > parts[a.key] ? b : a));
	return { part: top.key, from: top.from, to: top.to, share: parts[top.key] / total };
}

/** Seconds per hour of the day (0-23), all weekdays folded together: the listening clock. */
export function byHour(hours: number[]): number[] {
	return Array.from({ length: 24 }, (_, h) =>
		Array.from({ length: 7 }, (_, d) => hours[d * 24 + h] ?? 0).reduce((a, b) => a + b, 0)
	);
}

export type ListenerType = 'loyalist' | 'replayer' | 'explorer' | 'curator';

/** Which kind of listener the year shows, from the shape of the numbers. First match wins: one
 *  artist with a quarter of the time, one song with a twentieth of the plays (or few songs played
 *  many times each), mostly different songs, else a bit of everything. */
export function listenerType(s: {
	secs: number;
	plays: number;
	songs: number;
	topArtistSecs: number;
	topSongPlays: number;
}): ListenerType {
	if (s.secs && s.topArtistSecs / s.secs >= 0.25) return 'loyalist';
	if (s.plays && (s.topSongPlays / s.plays >= 0.05 || s.plays / Math.max(s.songs, 1) >= 4))
		return 'replayer';
	if (s.plays && s.songs / s.plays >= 0.6) return 'explorer';
	return 'curator';
}

/** A song's length ("3:45", "1:02:10") in seconds; 0 when unknown. */
export function lengthOf(duration: string | null | undefined): number {
	const m = /^(?:(\d+):)?(\d+):(\d{2})$/.exec(duration?.trim() ?? '');
	return m ? (Number(m[1] ?? 0) * 60 + Number(m[2])) * 60 + Number(m[3]) : 0;
}

/** How many times a song `duration` long fits into `secs`; 0 when its length is unknown. */
export function backToBack(secs: number, duration: string | null | undefined): number {
	const len = lengthOf(duration);
	return len ? Math.floor(secs / len) : 0;
}

/** Where a slide's song starts: a third of the way in, where a chorus usually is, with at least
 *  45 s left to hear. From the top when the length is unknown. */
export function previewAt(duration: string | null | undefined): number {
	const len = lengthOf(duration);
	return Math.max(0, Math.min(Math.round(len / 3), len - 45));
}

/** A starburst as a CSS `clip-path`: `points` spikes, the inner corners at `inner` of the radius. */
export function burst(points = 14, inner = 0.8): string {
	const corners = Array.from({ length: points * 2 }, (_, i) => {
		const r = (i % 2 ? inner : 1) * 50;
		const a = (i / (points * 2)) * 2 * Math.PI - Math.PI / 2;
		return `${(50 + Math.cos(a) * r).toFixed(2)}% ${(50 + Math.sin(a) * r).toFixed(2)}%`;
	});
	return `polygon(${corners.join(',')})`;
}

// Local personalization: the home Shortcuts grid, sidebar pins, and the play-recency / top-artist
// bookkeeping both of those need. Pure and rune-free on purpose — `personal.check.ts` runs it under
// plain node (`node --experimental-strip-types`). The reactive wrapper and persistence live in
// `player.svelte.ts`; nothing here touches storage, the network, or Svelte.
import type { BrowseItem } from './api';

/**
 * Grid capacity. Everything on the grid was put there by hand, with one exception: `seedPick` lets
 * the app suggest a tile (today only On Repeat, once it has enough songs to be worth one). A seeded
 * tile is never forced: it can't evict a hand-picked one, and removing it is permanent.
 */
export const MAX_PICKS = 18;
export const MAX_PINS = 3;
const MAX_RECENT = 100;
export const MAX_SEARCHES = 10;
/** Removals kept so a linked device that still has the search learns it went. */
const MAX_REMOVED = 50;

/**
  * A Shortcuts tile — always something the user added by hand. Array order in `picks` IS display
  * order: the user arranges the grid by dragging, so nothing else may reshuffle it.
  */
export type Pick = BrowseItem & {
	/** Bumped on every play/click — drives eviction only, never order. */
	lastUsedAt: number;
};

export type RecentEntry = BrowseItem & { at: number };

/**
 * A row in the local library. `synced` means the Library page's sync button has since put it on the
 * signed-in account too; the row stays here either way, because an account can be signed out of and
 * this machine's library is not the account's.
 */
export type Saved = BrowseItem & { synced?: boolean };

export type Personal = {
	picks: Pick[];
	/**
	 * Playlists, albums and artists saved to the library from this machine, newest first. This is
	 * the whole library for a signed-out user, and it sits alongside YouTube's own for a signed-in
	 * one: nothing here is account-scoped, so saves made before signing in stay put afterwards.
	 */
	saved: Saved[];
	/** Pinned sidebar playlists, at most MAX_PINS; array order is display order. */
	pins: string[];
	/**
	 * Sidebar chrome switched off, by id: `theme` (the light/dark switch, drawn by `Sidebar.svelte`)
	 * and `discord` (the invite button, same). Both are switched in Settings ▸ General ▸ Sidebar.
	 * Neither the rail itself nor the app's name is one of these: collapsing the rail is the toggle
	 * button's job, and hiding that button would strand anyone who did.
	 */
	hiddenParts: string[];
	/**
	 * Playlists kept out of the sidebar's list, by browseId. Nothing is deleted: the library still
	 * has them, and home, search and the playlist page don't look at this.
	 */
	hiddenPlaylists: string[];
	/** Last time each playlist/album/artist was played from, keyed by browseId. */
	recent: Record<string, RecentEntry>;
	/**
	 * Tiles the user has taken off the grid. Only `seedPick` consults it, so this is purely "don't
	 * suggest this again": a hand-added tile is unaffected, since `addPick` ignores the list.
	 */
	dismissedSeeds: string[];
	home: HomeLayout;
	/** Queries run on the search page, newest first, at most MAX_SEARCHES. */
	searches: SearchMark[];
	/** Searches taken out, newest first, and when the list was last cleared (unix ms): what a
	 *  linked device merges with, so a search removed here goes there too. */
	searchesRemoved: SearchMark[];
	searchesClearedAt: number;
};

/** A recent search, or the removal of one, and when (unix ms). The device link's field names. */
export type SearchMark = { q: string; at_ms: number };
/** Recent searches as linked devices send them (src-tauri/src/devicelink/sync.rs). */
export type SearchState = { items: SearchMark[]; removed: SearchMark[]; cleared_at_ms: number };

const isMark = (m: unknown): m is SearchMark =>
	!!m &&
	typeof (m as SearchMark).q === 'string' &&
	typeof (m as SearchMark).at_ms === 'number';

export type CardSize = 'small' | 'medium' | 'large';
export const CARD_SIZES: CardSize[] = ['small', 'medium', 'large'];

/** Everything Edit home sets. */
export type HomeLayout = {
	/** Section keys, see `arrangeSections`. */
	order: string[];
	hidden: string[];
	/** The mood chip row. */
	chips: boolean;
	/** The playing track's artwork behind the greeting; off, the header keeps the accent wash. */
	backdrop: boolean;
	/** Width of the cards on home's shelves. Rows of songs don't change. */
	cards: CardSize;
};

const defaultHome = (): HomeLayout => ({
	order: [],
	hidden: [],
	chips: true,
	backdrop: true,
	cards: 'medium'
});

export function empty(): Personal {
	return {
		picks: [],
		saved: [],
		pins: [],
		hiddenParts: [],
		hiddenPlaylists: [],
		recent: {},
		dismissedSeeds: [],
		home: defaultHome(),
		searches: [],
		searchesRemoved: [],
		searchesClearedAt: 0
	};
}

/** Tolerant parse of a persisted blob — a corrupt or older shape degrades to empty, never throws. */
export function hydrate(raw: unknown): Personal {
	const base = empty();
	if (!raw || typeof raw !== 'object') return base;
	const o = raw as Partial<Personal>;
	if (Array.isArray(o.picks)) {
		// `manual: false` marks a tile from the old auto-seeding build, which filled the grid on the
		// user's behalf. Those are dropped rather than inherited forever. (Today's `seedPick` is a
		// narrower thing: one suggestion, refusable, and it writes no `manual` flag.)
		base.picks = o.picks.filter(
			(p) => p && typeof p.id === 'string' && (p as { manual?: boolean }).manual !== false
		);
	}
	if (Array.isArray(o.saved)) {
		base.saved = o.saved.filter((s) => s && typeof s.id === 'string' && typeof s.kind === 'string');
	}
	if (Array.isArray(o.pins)) {
		base.pins = o.pins.filter((p) => typeof p === 'string').slice(0, MAX_PINS);
	}
	// Not checked against the two ids `Sidebar.svelte` tests: an id this build doesn't know hides
	// nothing, and dropping it would forget a part added by a newer build the moment an older one
	// wrote the blob.
	if (Array.isArray(o.hiddenParts)) {
		base.hiddenParts = o.hiddenParts.filter((k) => typeof k === 'string');
	}
	if (Array.isArray(o.hiddenPlaylists)) {
		base.hiddenPlaylists = o.hiddenPlaylists.filter((k) => typeof k === 'string');
	}
	if (o.recent && typeof o.recent === 'object') base.recent = o.recent;
	if (Array.isArray(o.dismissedSeeds)) {
		base.dismissedSeeds = o.dismissedSeeds.filter((id) => typeof id === 'string');
	}
	if (Array.isArray(o.searches)) {
		// Before linked devices a search was its text alone: kept in order, as if run just now.
		const now = Date.now();
		base.searches = (o.searches as unknown[])
			.map((s, i) => (typeof s === 'string' ? { q: s, at_ms: now - i } : s))
			.filter(isMark)
			.slice(0, MAX_SEARCHES);
	}
	if (Array.isArray(o.searchesRemoved)) {
		base.searchesRemoved = o.searchesRemoved.filter(isMark).slice(0, MAX_REMOVED);
	}
	if (typeof o.searchesClearedAt === 'number') base.searchesClearedAt = o.searchesClearedAt;
	if (o.home && typeof o.home === 'object') {
		const h = o.home as Partial<HomeLayout>;
		const keys = (v: unknown) =>
			Array.isArray(v) ? v.filter((k): k is string => typeof k === 'string') : [];
		const flag = (v: unknown, fallback: boolean) => (typeof v === 'boolean' ? v : fallback);
		base.home = {
			order: keys(h.order),
			hidden: keys(h.hidden),
			chips: flag(h.chips, true),
			backdrop: flag(h.backdrop, true),
			cards: CARD_SIZES.includes(h.cards as CardSize) ? (h.cards as CardSize) : 'medium'
		};
		// '@familiar' shipped after some users had already saved an arrangement, and an unranked key
		// sorts to the bottom of the feed. Slot it where the code puts it, once.
		const order = base.home.order;
		if (order.length && !order.includes('@familiar')) {
			const at = order.indexOf('@recent');
			order.splice(at < 0 ? order.length : at + 1, 0, '@familiar');
		}
		// Shortcuts sat above the arrangement until it became a section of its own; it stays on top.
		if (order.length && !order.includes('@shortcuts')) order.unshift('@shortcuts');
	}
	return base;
}

// --- Shortcuts grid -------------------------------------------------------------------------------

/** Append. Returns false when it was already on the grid (its recency is refreshed instead). */
export function addPick(p: Personal, item: BrowseItem, now = Date.now()): boolean {
	const existing = p.picks.find((x) => x.id === item.id);
	if (existing) {
		existing.lastUsedAt = now;
		return false;
	}
	p.picks.push({ ...item, lastUsedAt: now });
	evictStalest(p);
	return true;
}

/**
 * Where a drag lands: put `item` immediately before `beforeId`, or at the end when it's null.
 * Handles both jobs the grid needs — moving a tile already on it, and taking one dropped in from a
 * shelf. Addressing the drop by neighbour rather than by index keeps a rightward move off by one.
 */
export function placePick(
	p: Personal,
	item: BrowseItem,
	beforeId: string | null,
	now = Date.now()
): void {
	if (beforeId === item.id) return; // dropped on itself
	const existing = p.picks.find((x) => x.id === item.id);
	const rest = p.picks.filter((x) => x.id !== item.id);
	const tile: Pick = existing ?? { ...item, lastUsedAt: now };
	const at = beforeId ? rest.findIndex((x) => x.id === beforeId) : -1;
	if (at < 0) rest.push(tile);
	else rest.splice(at, 0, tile);
	p.picks = rest;
	evictStalest(p);
}

/** Over capacity: drop the tile the user has gone longest without playing or opening. */
function evictStalest(p: Personal): void {
	while (p.picks.length > MAX_PICKS) {
		const stalest = p.picks.reduce((a, b) => (b.lastUsedAt < a.lastUsedAt ? b : a));
		p.picks = p.picks.filter((x) => x !== stalest);
	}
}

/**
 * A tile the app suggests rather than one the user added. Refused if it's already on the grid, if
 * the user has ever removed it, or if the grid is full (a suggestion never evicts something the
 * user chose). Returns whether the grid changed.
 */
export function seedPick(p: Personal, item: BrowseItem, now = Date.now()): boolean {
	if (p.picks.length >= MAX_PICKS) return false;
	if (p.dismissedSeeds.includes(item.id)) return false;
	if (p.picks.some((x) => x.id === item.id)) return false;
	p.picks.push({ ...item, lastUsedAt: now });
	return true;
}

export function removePick(p: Personal, id: string): void {
	p.picks = p.picks.filter((x) => x.id !== id);
	// Every removal is remembered, not just seeded ones: the list only ever gates `seedPick`, and
	// working out which tiles were suggested would mean storing provenance we otherwise don't need.
	// ponytail: grows one string per distinct tile ever removed, so it's bounded by how many times
	// a human clicks the ✕. Cap it if that ever stops being true.
	if (!p.dismissedSeeds.includes(id)) p.dismissedSeeds.push(id);
}

/**
 * Drop everything that points at something which no longer exists — local files the user deleted
 * off disk. Returns how many grid tiles went, so the caller can say so. Unlike `removePick` this
 * doesn't remember the id: nothing was refused, the thing just stopped existing.
 */
export function forgetIds(p: Personal, ids: string[]): number {
	if (!ids.length) return 0;
	const gone = new Set(ids);
	const before = p.picks.length;
	p.picks = p.picks.filter((x) => !gone.has(x.id));
	p.pins = p.pins.filter((id) => !gone.has(id));
	for (const id of ids) delete p.recent[id];
	return before - p.picks.length;
}

/**
 * Mark a tile as used (played or clicked). Returns whether anything changed — most calls come from
 * cards that aren't on the grid, and the caller uses this to skip a pointless write.
 */
export function touchPick(p: Personal, id: string, now = Date.now()): boolean {
	const hit = p.picks.find((x) => x.id === id);
	if (!hit) return false;
	hit.lastUsedAt = now;
	return true;
}

/**
 * A stored card read back against the live library list. A Shortcuts tile and a recent both keep the
 * card as it looked the day it went in, so a playlist that has since gained tracks or changed cover
 * kept showing the old count right next to a library grid showing the new one (#67). The library
 * list is fetched and every add/remove patches it, so it wins wherever it holds the same id.
 * Anything the library doesn't know (On Repeat, a local album, something never saved) keeps its
 * snapshot, which is also what makes those tiles render offline.
 *
 * ponytail: library playlists and liked music, because those are what change under you. Feed it
 * `local.albums` too if a rescan ever leaves a local tile's count stale in the same way.
 */
export function freshen<T extends BrowseItem>(item: T, live: BrowseItem[]): T {
	const row = live.find((i) => i.id === item.id);
	if (!row) return item;
	return {
		...item,
		title: row.title,
		subtitle: row.subtitle ?? item.subtitle,
		thumbnail: row.thumbnail ?? item.thumbnail
	};
}

// --- Saved library ------------------------------------------------------------------------------

/** Save or unsave a playlist/album/artist. Returns whether it is saved now. */
export function toggleSaved(p: Personal, item: BrowseItem): boolean {
	if (p.saved.some((s) => s.id === item.id)) {
		p.saved = p.saved.filter((s) => s.id !== item.id);
		return false;
	}
	// The card as it was on screen: opening it refetches everything anyway, so a stale subtitle is
	// the worst this can go wrong, and storing it is what makes the grid render offline.
	p.saved = [{ ...item }, ...p.saved];
	return true;
}

export const isSaved = (p: Personal, id: string): boolean => p.saved.some((s) => s.id === id);

/** Saved here and also on the account, so the account's copy is the one to unsave while signed in. */
export const isSynced = (p: Personal, id: string): boolean =>
	p.saved.some((s) => s.id === id && s.synced === true);

/** What the Library's sync button still has to push. */
export const unsynced = (p: Personal): Saved[] => p.saved.filter((s) => !s.synced);

/**
 * Flag the rows that made it onto the account. They are kept, not dropped: deleting them is what
 * emptied the library the moment the user signed out again, and `mergeSaved` already collapses the
 * local row and YouTube's own into one card while signed in.
 */
export function markSynced(p: Personal, ids: string[]) {
	const done = new Set(ids);
	p.saved = p.saved.map((s) => (done.has(s.id) ? { ...s, synced: true } : s));
}

/**
 * One kind's saved cards followed by YouTube's own, minus anything in both. Deduped by id, which
 * matches across the two: a library grid and a search card come out of the same parser, so an album
 * saved here and liked on YouTube is one `MPRE…` either way.
 */
export function mergeSaved(
	p: Personal,
	items: BrowseItem[],
	kind: BrowseItem['kind']
): BrowseItem[] {
	const local = p.saved.filter((s) => s.kind === kind);
	if (!local.length) return items;
	const have = new Set(items.map((i) => i.id));
	return [...local.filter((s) => !have.has(s.id)), ...items];
}

// --- Sidebar pins + ordering -------------------------------------------------------------------

export function togglePin(p: Personal, id: string): 'pinned' | 'unpinned' | 'full' {
	if (p.pins.includes(id)) {
		p.pins = p.pins.filter((x) => x !== id);
		return 'unpinned';
	}
	if (p.pins.length >= MAX_PINS) return 'full';
	p.pins.push(id);
	return 'pinned';
}

/** Flip one sidebar part on or off. Returns whether it is hidden now. */
export function toggleSidebarPart(p: Personal, id: string): boolean {
	const hidden = p.hiddenParts.includes(id);
	p.hiddenParts = hidden ? p.hiddenParts.filter((x) => x !== id) : [...p.hiddenParts, id];
	return !hidden;
}

/** Show or hide one playlist in the rail's list. Returns whether it is hidden now. */
export function toggleHiddenPlaylist(p: Personal, id: string): boolean {
	const hidden = p.hiddenPlaylists.includes(id);
	p.hiddenPlaylists = hidden ? p.hiddenPlaylists.filter((x) => x !== id) : [...p.hiddenPlaylists, id];
	return !hidden;
}

/** The sidebar parts switched off, as a set the rail tests one element at a time. */
export const hiddenParts = (p: Personal): Set<string> => new Set(p.hiddenParts);

/** The playlists the rail's list leaves out. */
export const hiddenPlaylistIds = (p: Personal): Set<string> => new Set(p.hiddenPlaylists);

/**
 * Pinned first in pin order, then everything else by last played (ties and never-played items keep
 * the backend's order). Pinned ids are resolved through the live list and excluded from the tail,
 * so a playlist can never appear twice and a pin left over from a deleted playlist just vanishes.
 */
export function orderLibrary(items: BrowseItem[], p: Personal): BrowseItem[] {
	const byId = new Map(items.map((i) => [i.id, i]));
	const pinned = p.pins.map((id) => byId.get(id)).filter((i): i is BrowseItem => !!i);
	const pinnedIds = new Set(pinned.map((i) => i.id));
	const rest = items
		.map((item, index) => ({ item, index }))
		.filter(({ item }) => !pinnedIds.has(item.id))
		.sort(
			(a, b) =>
				(p.recent[b.item.id]?.at ?? 0) - (p.recent[a.item.id]?.at ?? 0) || a.index - b.index
		)
		.map(({ item }) => item);
	return [...pinned, ...rest];
}

/**
 * The rail's list before the playlists switched off in Settings are dropped: what was saved on this
 * machine and what the library holds, pinned first. A hidden playlist is still in this one, which
 * is why the ⋯ menu asks about it: the hidden row is exactly the one that needs its way back.
 */
export function railLibrary(p: Personal, items: BrowseItem[]): BrowseItem[] {
	return orderLibrary(mergeSaved(p, items, 'playlist'), p);
}

/**
 * What the rail draws: [`railLibrary`] with the hidden playlists out. Filtered after the ordering,
 * so one that is switched back on returns to the place it left.
 */
export function railPlaylists(p: Personal, items: BrowseItem[]): BrowseItem[] {
	const hidden = hiddenPlaylistIds(p);
	return railLibrary(p, items).filter((pl) => !hidden.has(pl.id));
}

// --- Home arrangement ---------------------------------------------------------------------------

/**
 * The YouTube shelves home knows, by the `kind` the innertube crate gives them (#476). Edit home
 * always lists these, under our own labels and keyed the same in every language. Anything else the
 * feed sends (an artist's shelf, "Recaps", or a known shelf whose title the crate's table lacks)
 * still shows, keyed by its title, and Edit home lists it only while it is loaded: listing every
 * title ever seen turned it into a pile of forty rows, half in a language the user had left.
 *
 * Forgotten favourites is a kind too, but home renders it as one of ours (`@forgotten`).
 */
export const HOME_KINDS = [
	'listen_again',
	'listen_together',
	'quick_picks',
	'from_library',
	'community',
	'fresh_finds',
	'albums_for_you',
	'trending',
	'featured_playlists',
	'new_releases',
	'mixed_for_you',
	'daily_discover',
	'music_videos'
] as const;
export type HomeKind = (typeof HOME_KINDS)[number];

/**
 * Home's sections in the order the user put them, hidden ones included (the Edit home panel has to
 * list those to offer them back). A section with no rank sorts to the end, keeping the order it
 * arrived in among its peers.
 *
 * Sorting only, never filtering: `hiddenSections` is the other half, and the two callers need the
 * unfiltered list and the visible one respectively.
 */
export function arrangeSections<T extends { key: string }>(sections: T[], p: Personal): T[] {
	const ranks = new Map(p.home.order.map((key, i) => [key, i]));
	// A finite sentinel, not Infinity: two unranked sections would subtract to NaN and the comparator
	// would stop being a comparator. Stable sort, so equal ranks keep the order they arrived in.
	const rank = (key: string) => ranks.get(key) ?? Number.MAX_SAFE_INTEGER;
	return sections.slice().sort((a, b) => rank(a.key) - rank(b.key));
}

/** The sections switched off. */
export function hiddenSections(p: Personal): { has(key: string): boolean } {
	return new Set(p.home.hidden);
}

/** Home as it ships. */
export function resetHome(p: Personal): void {
	p.home = defaultHome();
}

export function homeIsDefault(p: Personal): boolean {
	const d = defaultHome();
	const h = p.home;
	return (
		!h.order.length &&
		!h.hidden.length &&
		h.chips === d.chips &&
		h.backdrop === d.backdrop &&
		h.cards === d.cards
	);
}

/**
 * Arrangements saved before #476 keyed YouTube's shelves by their title. Rename each title the feed
 * now pairs with a kind, so a section the user hid or moved stays that way. Only the language the
 * feed is in can be matched; a title from any other one is left behind. Its rank goes with the next
 * save from Edit home (which orders only the rows it lists); a hidden one stays, matching nothing.
 *
 * Returns whether anything changed, so the caller, which runs on every page, can skip the write.
 */
export function adoptKinds(p: Personal, sections: { title: string; kind?: string }[]): boolean {
	const kinds = new Map(sections.flatMap((s) => (s.kind ? [[s.title, s.kind] as const] : [])));
	const renames = (keys: string[]) => keys.some((k) => kinds.has(k));
	// Writes only when something renames: the caller is an effect, and assigning an equal array
	// still counts as a change to whatever read the old one.
	if (!renames(p.home.order) && !renames(p.home.hidden)) return false;
	const rename = (keys: string[]) => [...new Set(keys.map((k) => kinds.get(k) ?? k))];
	p.home.order = rename(p.home.order);
	p.home.hidden = rename(p.home.hidden);
	return true;
}

// --- Recent searches ----------------------------------------------------------------------------

/**
 * Put a query at the front of the search history. The same words typed with different case or
 * spacing are one search, kept as last typed. Returns false for a blank query, which writes nothing.
 */
export function noteSearch(p: Personal, query: string, now = Date.now()): boolean {
	const q = query.trim().replace(/\s+/g, ' ');
	if (!q) return false;
	const key = q.toLowerCase();
	p.searches = [{ q, at_ms: stamp(p, now) }, ...p.searches.filter((s) => searchKey(s.q) !== key)].slice(
		0,
		MAX_SEARCHES
	);
	return true;
}

/** One search however it was typed: the same words with other case or spacing are one. */
export const searchKey = (q: string) => q.trim().replace(/\s+/g, ' ').toLowerCase();

/**
 * The time for a change made here: now, or just after anything already seen if a linked device's
 * clock runs ahead of ours (a dual-boot clock off by an hour), or a newer search would lose the
 * next merge to an older clear or removal.
 */
function stamp(p: Personal, now: number): number {
	const seen = Math.max(
		p.searchesClearedAt,
		...p.searches.map((s) => s.at_ms),
		...p.searchesRemoved.map((r) => r.at_ms)
	);
	return Math.max(now, seen + 1);
}

export function forgetSearch(p: Personal, query: string, now = Date.now()): void {
	const key = searchKey(query);
	const at = stamp(p, now);
	p.searches = p.searches.filter((s) => s.q !== query);
	p.searchesRemoved = [
		{ q: query, at_ms: at },
		...p.searchesRemoved.filter((r) => searchKey(r.q) !== key)
	].slice(0, MAX_REMOVED);
}

export function clearSearches(p: Personal, now = Date.now()): void {
	const at = stamp(p, now);
	p.searches = [];
	p.searchesRemoved = [];
	p.searchesClearedAt = at;
}

export const searchState = (p: Personal): SearchState => ({
	items: p.searches,
	removed: p.searchesRemoved,
	cleared_at_ms: p.searchesClearedAt
});

/**
 * Fold a linked device's searches into ours (the phone's `SearchState.merge`): per search the
 * latest time wins, and a search goes when a clear or a removal came after it. Writes only when
 * something changed, so the echo back to the other device stops after one round. `theirs` is off
 * the wire, so every field is checked.
 */
export function mergeSearches(p: Personal, theirs: Partial<SearchState>): boolean {
	const marks = (v: unknown) => (Array.isArray(v) ? v.filter(isMark) : []);
	const their = typeof theirs.cleared_at_ms === 'number' ? theirs.cleared_at_ms : 0;
	const clearedAt = Math.max(p.searchesClearedAt, their);
	const latest = (list: SearchMark[]) => {
		const by = new Map<string, SearchMark>();
		for (const m of list) {
			const had = by.get(searchKey(m.q));
			if (!had || m.at_ms > had.at_ms) by.set(searchKey(m.q), m);
		}
		return [...by.values()].filter((m) => m.at_ms > clearedAt).sort((a, b) => b.at_ms - a.at_ms);
	};
	const removed = latest([...p.searchesRemoved, ...marks(theirs.removed)]).slice(0, MAX_REMOVED);
	const gone = new Map(removed.map((r) => [searchKey(r.q), r.at_ms]));
	const items = latest([...p.searches, ...marks(theirs.items)])
		.filter((m) => m.at_ms > (gone.get(searchKey(m.q)) ?? -Infinity))
		.slice(0, MAX_SEARCHES);
	const before = JSON.stringify([p.searches, p.searchesRemoved, p.searchesClearedAt]);
	if (JSON.stringify([items, removed, clearedAt]) === before) return false;
	p.searches = items;
	p.searchesRemoved = removed;
	p.searchesClearedAt = clearedAt;
	return true;
}

// --- Recency + artist counts -------------------------------------------------------------------

/** Record that a playlist/album/artist was played from. */
export function noteRecent(p: Personal, item: BrowseItem, now = Date.now()): void {
	p.recent[item.id] = { ...item, at: now };
	const ids = Object.keys(p.recent);
	if (ids.length > MAX_RECENT) {
		// ponytail: newest-N window, not a history log. A real plays table is the upgrade if this
		// ever needs depth (counts, date ranges, a stats view).
		for (const id of ids.sort((a, b) => p.recent[b].at - p.recent[a].at).slice(MAX_RECENT)) {
			delete p.recent[id];
		}
	}
}

/** The most recently played-from playlists/albums/artists, newest first. */
export function recentItems(p: Personal, n = 12): RecentEntry[] {
	return Object.values(p.recent)
		.sort((a, b) => b.at - a.at)
		.slice(0, n);
}

/** Round-robin several result lists into one, deduped by id. */
export function interleave<T extends { id: string }>(lists: T[][], cap: number): T[] {
	const out: T[] = [];
	const seen = new Set<string>();
	const longest = lists.reduce((m, l) => Math.max(m, l.length), 0);
	for (let i = 0; i < longest && out.length < cap; i++) {
		for (const list of lists) {
			if (out.length >= cap) break;
			const item = list[i];
			if (item && !seen.has(item.id)) {
				seen.add(item.id);
				out.push(item);
			}
		}
	}
	return out;
}

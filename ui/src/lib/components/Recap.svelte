<script lang="ts">
	// The Recap: one calendar year of the plays counted for the stats page, told as a story of
	// slides over the whole app below the titlebar, and a share card to take away. Opened from the
	// stats page's banner in December and January; mounted by +layout behind `ui.recapOpen`.
	// Every number is the stats page's own (`listening_stats` with an end), so the two never
	// disagree. The only network is the top artists' photos (the stats page's cache) and covers.
	//
	// COLOUR: each slide is a field of its own colour with its own ink, Limusic's lime and red and a
	// few loud friends, not the theme's: this is an event, and it should not look like a settings
	// page. Every colour here is set together with the text that sits on it (`--bg` with `--ink`,
	// `--pop` with `--pop-ink`), so no theme can make a word unreadable.
	//
	// PERFORMANCE (docs/UI-PERFORMANCE.md): nothing behind the words repaints at rest except the
	// artist slide's name bands and the album slide's record, which loop as transforms of their own
	// layers, only while that slide is up, and not at all under reduced motion. Everything else is
	// an entrance that ends: the colour wipe between slides (a clip-path, 0.7 s), the pieces popping
	// in, the minutes rolling, one confetti burst.
	import { onDestroy, onMount } from 'svelte';
	import { MediaQuery } from 'svelte/reactivity';
	import { beforeNavigate } from '$app/navigation';
	import { fade } from 'svelte/transition';
	import { cubicInOut } from 'svelte/easing';
	import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/svelte';
	import {
		ArrowLeft01Icon,
		ArrowRight01Icon,
		Calendar03Icon,
		Cancel01Icon,
		Clock01Icon,
		Copy01Icon,
		Download04Icon,
		FireIcon,
		MusicNote01Icon,
		PlayIcon,
		PlayListAddIcon,
		RepeatIcon,
		Tick02Icon,
		UserIcon,
		VolumeHighIcon,
		VolumeMute02Icon
	} from '@hugeicons/core-free-icons';
	import LogoMark from './LogoMark.svelte';
	import LimusicLoader from './LimusicLoader.svelte';
	import ErrorState from './ErrorState.svelte';
	import RecapOdometer from './RecapOdometer.svelte';
	import RecapConfetti from './RecapConfetti.svelte';
	import * as api from '$lib/api';
	import type { ListeningStats, SongItem, TopArtist, TopSong } from '$lib/api';
	import { artistPage } from '$lib/browse';
	import { isMissingThumb, thumb } from '$lib/thumb';
	import { openNewPlaylist, pageCover, playback, toast, ui } from '$lib/player.svelte';
	import { inRoom } from '$lib/lt.svelte';
	import { link } from '$lib/link.svelte';
	import { typing } from '$lib/shortcuts';
	import { windowCorners } from '$lib/win.svelte';
	import {
		backToBack,
		biggestDay,
		burst,
		byHour,
		lengthOf,
		listenerType,
		longestRun,
		persona,
		heatWeeks,
		previewAt,
		RECAP_SEEN_KEY,
		SONG_DAYS_MIN,
		recapYear,
		yearWindow
	} from '$lib/recap';
	import { DAYPARTS, busiest, heat, listened, tagOf, type Daypart } from '$lib/stats';
	import { drawCard } from '$lib/recapcard';
	import { currentLocale, t } from '$lib/i18n.svelte';

	const close = () => (ui.recapOpen = false);
	// A link out (a dialog's, say) lands on a page this would only hide.
	beforeNavigate(close);

	// Outside December and January there's no banner to open this from; whatever opens it then
	// gets the year so far.
	const year = recapYear() ?? new Date().getFullYear();
	const [since, until] = yearWindow(year);

	let stats = $state.raw<ListeningStats | null>(null);
	let error = $state<string | null>(null);
	// 50 top songs: a few for the slides and the card, all of them for the playlist.
	const load = () =>
		api.listeningStats(since, until, 50).then(
			(s) => ((stats = s), (error = null)),
			(e) => (error = String(e))
		);
	let view: HTMLElement;
	onMount(() => {
		load();
		// Seen it: Home's popup has nothing left to tell.
		localStorage.setItem(RECAP_SEEN_KEY, String(year));
		// Into the story, so a screen reader starts here and Tab walks its controls.
		view.focus();
	});

	// The page under this is taken out of rendering once the fade in is done (+layout), as under
	// theater mode. Mounted without a fade, there is no introend to wait for.
	$effect(() => {
		const frame = requestAnimationFrame(() => {
			if (!view.getAnimations().length) pageCover.recap = true;
		});
		return () => {
			cancelAnimationFrame(frame);
			pageCover.recap = false;
		};
	});

	type Slide =
		| 'intro'
		| 'first'
		| 'time'
		| 'guess'
		| 'song'
		| 'artist'
		| 'album'
		| 'clock'
		| 'type'
		| 'outro';
	const slides = $derived.by<Slide[]>(() => {
		if (!stats?.plays) return [];
		const has: [Slide, unknown][] = [
			['intro', true],
			['first', stats.firstSong],
			['time', true],
			['guess', stats.topSongs.length >= 3],
			['song', stats.topSongs.length],
			['artist', stats.topArtists.length],
			['album', stats.topAlbums.length],
			['clock', busiest(stats.hours)],
			['type', stats.songs],
			['outro', true]
		];
		return has.filter(([, ok]) => ok).map(([s]) => s);
	});
	let index = $state(0);
	const slide = $derived(slides[index]);
	// Where the next slide's colour wipes in from: the side you moved toward.
	let from = '100% 50%';
	function go(i: number) {
		const to = Math.max(0, Math.min(slides.length - 1, i));
		if (to === index) return;
		from = to > index ? '100% 50%' : '0% 50%';
		index = to;
	}

	// Captured, so it runs before the app's own arrows (seek) and marks the key handled, which the
	// app's handler then leaves alone. Not while a dialog over this (new playlist) or a field has it.
	function onKey(e: KeyboardEvent) {
		if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || typing(e.target)) return;
		const owner =
			e.target instanceof HTMLElement && e.target.closest('[role=dialog],[role=alertdialog],[role=menu]');
		if (owner && owner !== view) return;
		const step = { ArrowRight: 1, PageDown: 1, ArrowLeft: -1, PageUp: -1 }[e.key];
		if (step) go(index + step);
		else if (e.key === 'Escape') close();
		else return;
		e.preventDefault();
	}

	const reduced = new MediaQuery('prefers-reduced-motion: reduce');
	/** The next slide's colour opens over the last one as a circle from the side it came from. */
	const wipe = (_: Element) => ({
		duration: reduced.current ? 0 : 700,
		easing: cubicInOut,
		css: (t: number) => `clip-path: circle(${(t * 150).toFixed(2)}% at ${from})`
	});
	/** The last slide stays put underneath until the wipe has covered it. */
	const hold = (_: Element) => ({
		duration: reduced.current ? 0 : 700,
		css: () => 'z-index: 0; pointer-events: none'
	});

	// --- Colour ---------------------------------------------------------------------------------
	const LIME = '#B8F53A';
	const RED = '#F21B3F';
	const INK = '#0D0B14';
	const CREAM = '#FFF6EA';
	const VIOLET = '#5B2EFF';
	const LEMON = '#FFE14D';
	type Pal = { bg: string; ink: string; pop: string; popInk: string; sky?: string };
	const PAL: Record<Exclude<Slide, 'clock'>, Pal> = {
		intro: { bg: LIME, ink: INK, pop: RED, popInk: CREAM },
		first: { bg: VIOLET, ink: CREAM, pop: LEMON, popInk: INK },
		time: { bg: '#FF7A1A', ink: INK, pop: VIOLET, popInk: CREAM },
		guess: { bg: INK, ink: CREAM, pop: LIME, popInk: INK },
		song: { bg: RED, ink: CREAM, pop: LIME, popInk: INK },
		artist: { bg: '#1F6BFF', ink: CREAM, pop: LEMON, popInk: INK },
		album: { bg: LEMON, ink: INK, pop: RED, popInk: CREAM },
		type: { bg: '#FF5CA8', ink: INK, pop: VIOLET, popInk: CREAM },
		outro: { bg: INK, ink: CREAM, pop: LIME, popInk: INK }
	};
	// The listening clock wears the sky of the part of the day it found.
	const STARS = Array.from({ length: 30 }, (_, i) => {
		const s = (1 + (i % 3) * 0.7).toFixed(1);
		return `radial-gradient(${s}px ${s}px at ${((i * 37.3) % 100).toFixed(1)}% ${((i * 61.7) % 75).toFixed(1)}%, #fff, transparent)`;
	}).join(',');
	const SKY: Record<Daypart, Pal> = {
		morning: {
			bg: '#FFB38A',
			ink: '#2A0E00',
			pop: RED,
			popInk: CREAM,
			sky: 'radial-gradient(circle at 86% 18%, #FFE9A8 0 9vmin, rgb(255 233 168 / 0.35) 9.5vmin 15vmin, transparent 30vmin)'
		},
		afternoon: {
			bg: '#7CD4FF',
			ink: '#06213A',
			// Red, not the lemon the dark skies use: lemon on light blue is 1.3:1.
			pop: RED,
			popInk: CREAM,
			sky: 'radial-gradient(circle at 84% 16%, #FFF3B0 0 9vmin, rgb(255 243 176 / 0.4) 9.5vmin 15vmin, transparent 28vmin)'
		},
		evening: {
			bg: '#FF6B4A',
			ink: CREAM,
			pop: LEMON,
			popInk: INK,
			sky: 'radial-gradient(circle at 50% 108%, #FFD36E 0 18vmin, transparent 18.5vmin), linear-gradient(#FF6B4A, #C2307A 62%, #5B2EFF)'
		},
		night: {
			bg: '#0B1030',
			ink: '#EAF0FF',
			pop: LEMON,
			popInk: INK,
			sky: `radial-gradient(circle at 84% 20%, #FFF4D6 0 6vmin, rgb(255 244 214 / 0.18) 6.5vmin 13vmin, transparent 24vmin), ${STARS}`
		}
	};
	const palOf = (s: Slide): Pal => (s === 'clock' ? SKY[who?.part ?? 'night'] : PAL[s]);
	const paint = (p: Pal) =>
		`--bg:${p.bg};--ink:${p.ink};--pop:${p.pop};--pop-ink:${p.popInk};color:${p.ink};background-color:${p.bg};background-image:${p.sky ?? 'none'}`;
	const pal = $derived(slide ? palOf(slide) : PAL.intro);
	const BURST = burst(14, 0.8);
	const CONFETTI = [LIME, RED, LEMON, VIOLET, '#FF5CA8', CREAM];

	// --- Numbers --------------------------------------------------------------------------------
	const tag = $derived(tagOf(currentLocale.id));
	const num = $derived(new Intl.NumberFormat(tag));
	const percent = $derived(new Intl.NumberFormat(tag, { style: 'percent' }));
	const fmt = (opts: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(tag, opts);
	const long = (unit: 'minute' | 'hour' | 'day', n: number) =>
		new Intl.NumberFormat(tag, { style: 'unit', unit, unitDisplay: 'long' }).format(n);
	/** The word of "18,572 minutes", to set under the big number. */
	const unitWord = (unit: 'minute', n: number) =>
		new Intl.NumberFormat(tag, { style: 'unit', unit, unitDisplay: 'long' })
			.formatToParts(n)
			.filter((p) => p.type === 'unit')
			.map((p) => p.value)
			.join('');
	const hourName = (h: number) => fmt({ hour: 'numeric' }).format(new Date(2026, 0, 4, h));
	const plays = (n: number) => t('library.play_count', { count: num.format(n) });

	// The history may start inside the year: plays were only kept for good from 1.3.0 on.
	const partial = $derived(stats?.firstAt != null && stats.firstAt > since);
	const minutes = $derived(Math.round((stats?.secs ?? 0) / 60));
	const days = $derived(stats?.days ?? []);
	const big = $derived(biggestDay(days));
	const streak = $derived(longestRun(days));
	// Days the year has had so far, from where counting started.
	const dayCount = $derived.by(() => {
		const from = Math.max(since, stats?.firstAt ?? since) * 1000;
		const to = Math.min(until * 1000 - 1, Date.now());
		const midnight = (ms: number) => new Date(new Date(ms).toDateString()).getTime();
		return Math.round((midnight(to) - midnight(from)) / 864e5) + 1;
	});
	const who = $derived(stats ? persona(stats.hours) : null);
	// The songs of that part of the day, for the listening clock.
	let partSongs = $state.raw<TopSong[]>([]);
	$effect(() => {
		const part = who;
		if (!part) return;
		api.recapHourSongs(since, until, part.from, part.to).then(
			(s) => (partSongs = s),
			() => {}
		);
	});
	const clock = $derived(stats ? byHour(stats.hours) : []);
	const weekday = $derived(stats ? busiest(stats.hours) : null);
	const inPart = (h: number, part: Daypart) => {
		const p = DAYPARTS.find((d) => d.key === part)!;
		return p.from < p.to ? h >= p.from && h < p.to : h >= p.from || h < p.to;
	};
	const topSong = $derived(stats?.topSongs[0]);
	// Its year day by day, GitHub's contribution grid, when it came back on enough days to make one:
	// from the first day the year has a play (the history may start late) to today or 31 December.
	let songDays = $state.raw<[string, number][]>([]);
	$effect(() => {
		const id = topSong?.song.video_id;
		if (id) api.recapSongDays(id, since, until).then((d) => (songDays = d), () => {});
	});
	const songGrid = $derived.by(() => {
		if (songDays.length < SONG_DAYS_MIN || !days.length) return null;
		const to = new Date(Math.min(until * 1000 - 1, Date.now()));
		return {
			weeks: heatWeeks(songDays, new Date(`${days[0][0]}T00:00`), to),
			max: Math.max(...songDays.map(([, n]) => n)),
			run: longestRun(songDays)
		};
	});
	/** The grid's five shades by `heat`: a well a little darker than the slide for a day without
	 *  it, then the ink turning into the pop colour (cream into lime on red). Ink thinned over the
	 *  slide read as faint pink. */
	const SHADES = [
		'color-mix(in srgb, #000 18%, var(--bg))',
		...[35, 60, 80, 100].map((p) => `color-mix(in srgb, var(--pop) ${p}%, var(--ink))`)
	];
	const repeats = $derived(stats && topSong ? backToBack(stats.secs, topSong.song.duration) : 0);
	const kind = $derived(
		stats
			? listenerType({
					secs: stats.secs,
					plays: stats.plays,
					songs: stats.songs,
					topArtistSecs: stats.topArtists[0]?.secs ?? 0,
					topSongPlays: topSong?.plays ?? 0
				})
			: 'curator'
	);
	const kindLine = $derived.by(() => {
		if (!stats) return '';
		const artist = stats.topArtists[0];
		return t(`recap.types.${kind}.line`, {
			artist: artist?.name ?? '',
			percent: percent.format(stats.secs ? (artist?.secs ?? 0) / stats.secs : 0),
			song: topSong?.song.title ?? '',
			plays: plays(topSong?.plays ?? 0),
			songs: num.format(stats.songs),
			artists: num.format(stats.artists)
		});
	});

	// The minutes roll once their slide is up: the strip has to be drawn at zero first.
	let rolled = $state(false);
	$effect(() => {
		if (slide !== 'time') return;
		let frame = requestAnimationFrame(() => (frame = requestAnimationFrame(() => (rolled = true))));
		return () => {
			cancelAnimationFrame(frame);
			rolled = false;
		};
	});

	// The guessing game: the top three in an order fixed for this opening.
	const order = [0, 1, 2].sort(() => Math.random() - 0.5);
	const choices = $derived<SongItem[]>(
		stats && stats.topSongs.length >= 3 ? order.map((i) => stats!.topSongs[i].song) : []
	);
	let picked = $state<number | null>(null);
	const pickedRight = $derived(
		picked !== null && choices[picked]?.video_id === topSong?.song.video_id
	);

	// Artist photos only live on their pages: five at most, through the stats page's cache.
	let photos = $state<Record<string, string>>({});
	let failed = $state<Record<string, boolean>>({});
	$effect(() => {
		for (const { id } of stats?.topArtists.slice(0, 5) ?? []) {
			if (!id?.startsWith('UC')) continue;
			artistPage(id).then((p) => {
				const src = p?.avatar ?? p?.thumbnail;
				if (src) photos = { ...photos, [id]: src };
			});
		}
	});
	// A big cover may not exist at 800px (a video's maxres file, a size the CDN refuses): the album
	// slide's sleeve stayed empty while its record, a small copy, showed. Step down to 400, then to
	// the logo.
	let small = $state<Record<string, boolean>>({});
	const coverFailed = (src: string) => {
		if (small[src]) failed = { ...failed, [src]: true };
		else small = { ...small, [src]: true };
	};
	const artistArt = (a: TopArtist) =>
		[a.id ? photos[a.id] : undefined, a.thumbnail].find((s) => s && !failed[s]);

	// --- Soundtrack ---------------------------------------------------------------------------
	// Each slide plays its own song on a preview player (`preview.rs`): the queue, the stats, the
	// scrobbles and YouTube's history never see it. What was playing is paused for it and resumed
	// after. Not in a Listen Together room or as a phone's remote, where pausing would pause the
	// room or the phone.
	// Live, not read once: a room joined or a phone linked from the titlebar while this is open
	// stops the soundtrack before it can pause the room or the phone.
	const canPlay = $derived(!inRoom() && !link.remote);
	let sound = $state(!inRoom() && !link.remote);
	/** The song on the preview player now. */
	let previewing: string | null = null;
	/** Whether we paused the main player, so closing resumes it. */
	let pausedMain = false;
	/** Bumped by every start and stop: a start that has been overtaken does nothing more. */
	let ask = 0;
	/** An artist's song: by channel where the song links one, else by the whole credit. A name
	 *  inside another ("Phoenix" in "Phoenix Rising") is not a match. */
	const byArtist = (s: SongItem, a: TopArtist) => {
		const linked = s.artist_runs?.filter((r) => r.id) ?? [];
		if (a.id && linked.length) return linked.some((r) => r.id === a.id);
		const name = a.name.toLowerCase();
		return (
			s.artists.toLowerCase() === name ||
			!!s.artist_runs?.some((r) => r.text.trim().toLowerCase() === name)
		);
	};
	/** The song a slide plays; `undefined` keeps the one already playing. The guessing game keeps
	 *  the last one, so it never gives the answer away. */
	const soundtrack = $derived.by<SongItem | undefined>(() => {
		if (!stats) return undefined;
		const top = stats.topSongs;
		if (slide === 'intro' || slide === 'first') return stats.firstSong?.song ?? top[1]?.song;
		if (slide === 'song' || slide === 'outro') return top[0]?.song;
		if (slide === 'artist') {
			const a = stats.topArtists[0];
			return a && top.find((s) => byArtist(s.song, a))?.song;
		}
		if (slide === 'album') return top.find((s) => s.song.album_id === stats!.topAlbums[0]?.id)?.song;
		if (slide === 'clock') return partSongs[0]?.song;
		return undefined;
	});
	async function startSong(song: SongItem) {
		const mine = ++ask;
		previewing = song.video_id;
		if (!pausedMain && playback.now && !playback.paused) {
			try {
				await api.togglePause();
				pausedMain = true;
			} catch {
				// The music we'd pause is still playing: don't play over it.
				if (mine === ask) previewing = null;
				return;
			}
		}
		if (mine !== ask) return;
		try {
			await api.previewPlay(
				song.video_id,
				!!song.is_upload,
				lengthOf(song.duration),
				previewAt(song.duration)
			);
		} catch (e) {
			console.warn('recap soundtrack', e);
			// Nothing plays in its place, so give the paused music back.
			if (mine === ask) stopSound();
		}
	}
	function stopSound() {
		ask++;
		previewing = null;
		api.previewStop().catch(() => {});
		if (pausedMain) {
			pausedMain = false;
			api.togglePause().catch(() => {});
		}
	}
	$effect(() => {
		if (!canPlay && sound) {
			sound = false;
			stopSound();
		}
	});
	// A beat after the slide lands, so flicking through doesn't start a song per slide.
	$effect(() => {
		const song = soundtrack;
		if (!sound || !canPlay || !song || song.video_id === previewing) return;
		const timer = setTimeout(() => startSong(song), 350);
		return () => clearTimeout(timer);
	});
	// Someone started the main player again (Space, a media key): their music wins.
	let wasPaused = playback.paused;
	$effect(() => {
		const paused = playback.paused;
		if (wasPaused && !paused && previewing) {
			ask++;
			pausedMain = false;
			sound = false;
			previewing = null;
			api.previewStop().catch(() => {});
		}
		wasPaused = paused;
	});
	function toggleSound() {
		sound = !sound;
		if (!sound) stopSound();
	}
	let alive = true;
	onDestroy(() => (alive = false));
	// Starts at the app's own level; moving it changes only the soundtrack's.
	let volume = $state(Math.round(playback.volume));
	function setVolume(v: number) {
		volume = v;
		api.previewVolume(v).catch(() => {});
	}
	onDestroy(stopSound);

	// --- The share card, drawn once when the last slide first comes up ---------------------------
	let card = $state<{ png: Uint8Array; url: string } | null>(null);
	let cardFailed = $state(false);
	let drawing = false;
	$effect(() => {
		if (slide !== 'outro' || card || cardFailed || drawing || !stats) return;
		drawing = true;
		const s = stats;
		const top = s.topSongs[0]?.song;
		drawCard({
			heading: t('recap.title', { year }),
			minutes: num.format(minutes),
			minutesLabel: t('recap.card_minutes'),
			songLabel: t('recap.card_song'),
			song: { title: top?.title ?? '', artist: top?.artists ?? '', cover: thumb(top?.thumbnail, 544) },
			artistsLabel: t('stats.top_artists'),
			artists: s.topArtists.slice(0, 5).map((a) => a.name),
			songsLabel: t('stats.top_songs'),
			songs: s.topSongs.slice(0, 5).map((x) => x.song.title),
			badge: t(`recap.types.${kind}.name`)
		})
			.then((png) => {
				if (!alive) return;
				card = { png, url: URL.createObjectURL(new Blob([png as BlobPart], { type: 'image/png' })) };
			})
			.catch((e) => {
				console.error('recap card failed', e);
				cardFailed = true;
			})
			.finally(() => (drawing = false));
	});
	$effect(() => () => {
		if (card) URL.revokeObjectURL(card.url);
	});

	let busy = $state<'save' | 'copy' | null>(null);
	async function share(how: 'save' | 'copy') {
		if (!card || busy) return;
		busy = how;
		try {
			if (how === 'copy') {
				await api.copyRecapCard(card.png);
				toast.success(t('recap.copied'));
			} else if (await api.saveRecapCard(card.png, `limusic-recap-${year}.png`)) {
				toast.success(t('recap.saved'));
			}
		} catch (e) {
			toast.error(String(e));
		} finally {
			busy = null;
		}
	}
	const topSongs = $derived(stats?.topSongs.map((s) => s.song) ?? []);
	const playlistName = $derived(t('recap.playlist_name', { year }));

	const KINDS = ['loyalist', 'replayer', 'explorer', 'curator'] as const;
	const H2 = 'font-black leading-[1.02] tracking-[-0.03em]';
	/** A title's size, from its length, in its column's width (`cqi`): set to the window it ran to
	 *  three lines in a narrow column and was cut off, short as it was. */
	function fit(text: string): string {
		const n = [...text].length;
		const cq = n <= 8 ? 16 : n <= 14 ? 12 : n <= 22 ? 9.5 : n <= 34 ? 7.5 : n <= 50 ? 6 : 5;
		return `font-size:clamp(1.75rem,${cq}cqi,6rem)`;
	}
	/** The text column beside a picture: a size container, so `fit` measures against it. */
	const COL = 'min-w-0 [container-type:inline-size]';
	const BTN =
		'inline-flex h-12 cursor-pointer items-center gap-2 rounded-full px-6 font-bold transition-transform hover:scale-[1.03] active:scale-[0.98] disabled:pointer-events-none disabled:opacity-50';
</script>

{#snippet kicker(text: string, d = 0)}
	<p
		class="rise inline-flex rounded-full border-2 border-current px-3.5 py-1 text-xs font-extrabold uppercase tracking-[0.18em]"
		style="--d:{d}"
	>
		{text}
	</p>
{/snippet}

{#snippet sticker(text: string, cls: string, d = 5)}
	<div
		class="slap absolute z-10 grid place-items-center {cls}"
		style="clip-path:{BURST};background:var(--pop);color:var(--pop-ink);--d:{d}"
	>
		<span class="px-[18%] text-center font-black leading-[1.05]">{text}</span>
	</div>
{/snippet}

{#snippet cover(src: string | null | undefined, cls = '', round = false)}
	<div
		class="relative overflow-hidden bg-black/20 shadow-[0_24px_60px_-12px_rgb(0_0_0/0.5)] {round
			? 'rounded-full'
			: 'rounded-2xl'} {cls}"
	>
		{#if src && !failed[src]}
			<!-- The small copy underneath shows while the big one loads (the slides' other images
			     ask for it, so it is usually in hand already). -->
			<img
				src={thumb(src, small[src] ? 400 : 800)}
				alt=""
				class="h-full w-full bg-cover bg-center object-cover {round ? 'object-[center_22%]' : ''}"
				style="background-image:url('{thumb(src, 200)}')"
				draggable="false"
				onerror={() => coverFailed(src)}
				onload={(e) => isMissingThumb(e) && coverFailed(src)}
			/>
		{:else}
			<LogoMark class="absolute left-[28%] top-[28%] size-[44%] opacity-40" />
		{/if}
	</div>
{/snippet}

{#snippet halftone(cls: string)}
	<div class="halftone pointer-events-none absolute {cls}" aria-hidden="true"></div>
{/snippet}

{#snippet fact(icon: IconSvgElement, label: string, value: string, detail: string | undefined, d: number, tilt: number)}
	<div
		class="rise rounded-2xl px-5 py-4 text-left shadow-[0_12px_30px_-10px_rgb(0_0_0/0.45)]"
		style="background:var(--ink);color:var(--bg);rotate:{tilt}deg;--d:{d}"
	>
		<div class="flex items-center gap-1.5 text-xs font-bold uppercase tracking-wider opacity-75">
			<HugeiconsIcon {icon} class="size-3.5" />{label}
		</div>
		<div class="mt-1.5 text-2xl font-black tabular-nums">{value}</div>
		{#if detail}<div class="mt-0.5 text-sm font-medium opacity-75">{detail}</div>{/if}
	</div>
{/snippet}

<svelte:window onkeydowncapture={onKey} />

<!-- Below the titlebar, which keeps the window's controls and its drag area (it sits at z-50 and
     drew over a full-window version of this). z-40: under dialogs and toasts, so the new-playlist
     dialog and the save toast land on top. -->
<div
	bind:this={view}
	transition:fade={{ duration: 220 }}
	onintroend={() => (pageCover.recap = true)}
	onoutrostart={() => (pageCover.recap = false)}
	class="recap fixed inset-x-0 bottom-0 top-9 z-40 overflow-hidden outline-none {windowCorners()
		? 'rounded-b-[12px]'
		: ''}"
	style={paint(pal)}
	tabindex="-1"
	role="dialog"
	aria-modal="true"
	aria-label={t('recap.title', { year })}
>
	{#if error && !stats}
		<div class="flex h-full bg-background text-foreground">
			<div class="m-auto"><ErrorState message={error} onRetry={load} /></div>
		</div>
	{:else if !stats}
		<div class="flex h-full"><LimusicLoader class="m-auto size-12" /></div>
	{:else if !slides.length}
		<div class="rise flex h-full flex-col items-center justify-center gap-4 px-10 text-center">
			<LogoMark class="size-16" />
			<h2 class="text-4xl font-black tracking-tight">{t('recap.empty_title')}</h2>
			<p class="max-w-md text-lg font-medium opacity-80">{t('recap.empty', { year })}</p>
		</div>
	{:else}
		{#key slide}
			{@const p = palOf(slide)}
			<section in:wipe out:hold class="absolute inset-0 z-[1] flex overflow-y-auto" style={paint(p)}>
				{#if slide === 'intro'}
					{@const covers = [
						...new Set(stats.topSongs.map((s) => s.song.thumbnail).filter(Boolean))
					].slice(0, 5)}
					{@render halftone('-right-[5%] -top-[10%] size-[60vmin]')}
					{@render halftone('-bottom-[20%] -left-[10%] size-[50vmin]')}
					<div class="relative m-auto grid w-full max-w-6xl items-center gap-12 px-24 py-20 md:grid-cols-[minmax(0,1fr)_auto]">
						<!-- A size container, so the year is set to the width its column has: a size of
						     its own ran under the polaroids at most window widths. -->
						<div class="[container-type:inline-size]">
							{@render kicker(t('recap.intro_kicker'))}
							<h1
								class="mt-4 flex text-[min(15rem,36cqi)] font-black leading-[0.85] tracking-[-0.05em] tabular-nums"
								style="text-shadow:0.05em 0.05em 0 var(--pop)"
								aria-label={String(year)}
							>
								{#each String(year) as ch, i (i)}
									<span class="drop inline-block" style="--d:{1 + i}" aria-hidden="true">{ch}</span>
								{/each}
							</h1>
							<p class="rise mt-6 text-[clamp(1.5rem,2.6vw,2.25rem)] font-extrabold leading-tight" style="--d:5">
								{t('recap.intro_title')}
							</p>
							{#if partial}
								<p class="rise mt-3 max-w-md font-medium opacity-75" style="--d:6">
									{t('recap.intro_partial', {
										date: fmt({ dateStyle: 'long' }).format(new Date(stats.firstAt! * 1000))
									})}
								</p>
							{/if}
							<button
								type="button"
								class="rise mt-8 {BTN}"
								style="--d:7;background:var(--ink);color:var(--bg)"
								onclick={() => go(1)}
							>
								{t('recap.start')}<HugeiconsIcon icon={ArrowRight01Icon} class="size-5" />
							</button>
						</div>
						<!-- The year's top covers as polaroids taped to the page. -->
						<div class="relative mx-auto size-[min(52vh,28rem)]" aria-hidden="true">
							{#each covers as src, i (src)}
								{@const spot = [
									'left-[20%] top-[16%] z-50 w-[58%] rotate-[-4deg]',
									'left-[-2%] top-[0%] z-40 w-[42%] rotate-[-13deg]',
									'right-[-4%] top-[4%] z-30 w-[40%] rotate-[11deg]',
									'bottom-[-2%] left-[2%] z-20 w-[38%] rotate-[9deg]',
									'bottom-[-4%] right-[0%] z-10 w-[42%] rotate-[-8deg]'
								][i]}
								<div class="pop absolute bg-white p-[3.5%] pb-[14%] shadow-[0_18px_40px_-10px_rgb(0_0_0/0.45)] {spot}" style="--d:{2 + i}">
									<img src={thumb(src, 400)} alt="" draggable="false" class="aspect-square w-full object-cover" />
									<span class="absolute -top-[6%] left-[30%] h-[12%] w-[40%] rotate-[-5deg] bg-white/55"></span>
								</div>
							{/each}
							{@render sticker(
								t('recap.intro_sticker', { count: num.format(stats.songs) }),
								'-bottom-[6%] left-[36%] size-[min(16vh,8.5rem)] rotate-[-10deg] text-[clamp(0.85rem,1.9vh,1.15rem)]',
								8
							)}
						</div>
					</div>
				{:else if slide === 'first' && stats.firstSong}
					{@const f = stats.firstSong}
					{@const at = new Date(f.at * 1000)}
					<div
						class="pointer-events-none absolute -bottom-[0.18em] -left-[0.04em] whitespace-nowrap text-[min(42vh,30vw)] font-black leading-none opacity-[0.12]"
						aria-hidden="true"
					>
						01
					</div>
					<div class="relative m-auto grid w-full max-w-7xl items-center gap-14 px-24 py-20 md:grid-cols-[auto_minmax(0,1fr)]">
						<div class="pop relative mx-auto" style="--d:3">
							{@render cover(f.song.thumbnail, 'size-[min(46vh,30rem)] rotate-[-3deg]')}
							<!-- A timestamp label slapped on the sleeve. -->
							<div
								class="slap absolute -right-[8%] -top-[6%] z-10 flex rotate-[6deg] items-center gap-1.5 rounded-lg px-3 py-2 text-lg font-black tabular-nums shadow-lg"
								style="background:var(--pop);color:var(--pop-ink);--d:6"
							>
								<HugeiconsIcon icon={Clock01Icon} class="size-5" />{fmt({ hour: 'numeric', minute: '2-digit' }).format(at)}
							</div>
						</div>
						<div class={COL}>
							{@render kicker(t('recap.first_kicker'), 1)}
							<p class="rise mt-5 text-[clamp(1.5rem,2.8vw,2.5rem)] font-extrabold leading-tight" style="--d:2">
								{fmt({ weekday: 'long', month: 'long', day: 'numeric' }).format(at)}
							</p>
							<p class="rise mt-6 text-xl font-semibold opacity-80" style="--d:4">{t('recap.first_lead')}</p>
							<h2 class="rise mt-2 line-clamp-3 {H2}" style="--d:5;{fit(f.song.title)}">{f.song.title}</h2>
							<p class="rise mt-3 truncate text-xl font-semibold opacity-80" style="--d:6">{f.song.artists}</p>
						</div>
					</div>
				{:else if slide === 'time'}
					{@render halftone('-left-[8%] -top-[15%] size-[55vmin]')}
					{@render halftone('-bottom-[25%] -right-[5%] size-[65vmin]')}
					<div class="relative m-auto flex w-full max-w-5xl flex-col items-center px-24 py-20 text-center">
						<p class="rise text-[clamp(1.25rem,2.4vw,2rem)] font-extrabold" style="--d:0">{t('recap.time_lead')}</p>
						<p class="odometer pop mt-4 text-[clamp(5rem,15vw,13rem)] font-bold tracking-tight" style="--d:1">
							<RecapOdometer value={minutes} {tag} run={rolled || reduced.current} />
						</p>
						<p class="rise -mt-1 text-[clamp(1.75rem,3.5vw,3rem)] font-black uppercase tracking-tight" style="--d:2">
							{unitWord('minute', minutes)}
						</p>
						<p class="rise mt-5 max-w-2xl text-xl font-semibold" style="--d:9">
							{repeats >= 2 && topSong
								? t('recap.time_repeat', { song: topSong.song.title, count: num.format(repeats) })
								: t('recap.time_hours', { hours: long('hour', Math.round(minutes / 60)) })}
						</p>
						<div class="mt-12 grid w-full max-w-3xl gap-4 sm:grid-cols-3">
							{@render fact(
								Calendar03Icon,
								t('recap.active_days'),
								num.format(days.length),
								days.length >= dayCount
									? t('recap.every_day')
									: t('recap.active_days_of', { count: num.format(dayCount) }),
								10,
								-2
							)}
							{@render fact(FireIcon, t('recap.longest_streak'), long('day', streak), undefined, 11, 1.5)}
							{#if big}
								{@render fact(
									MusicNote01Icon,
									t('recap.biggest_day'),
									fmt({ month: 'long', day: 'numeric' }).format(big.date),
									`${listened(big.secs, tag)}. ${t('recap.biggest_day_hint')}`,
									12,
									-1
								)}
							{/if}
						</div>
					</div>
				{:else if slide === 'guess'}
					<div class="relative m-auto flex w-full max-w-5xl flex-col items-center px-24 py-20 text-center">
						{@render kicker(t('recap.guess_kicker'))}
						<h2 class="rise mt-5 max-w-3xl text-[clamp(2rem,4.2vw,4rem)] font-black leading-[1] tracking-[-0.03em]" style="--d:1">
							{t('recap.guess_title')}
						</h2>
						<div class="mt-12 grid w-full grid-cols-3 gap-[min(3vw,2.5rem)]">
							{#each choices as song, i (song.video_id)}
								{@const right = song.video_id === topSong?.song.video_id}
								<button
									type="button"
									class="pop group relative cursor-pointer text-left disabled:cursor-default {picked !== null &&
									!right
										? 'opacity-45'
										: ''} {picked === i && !right ? 'shake' : ''}"
									style="--d:{2 + i};rotate:{[-3, 1.5, 3][i]}deg"
									disabled={picked !== null}
									onclick={() => (picked = i)}
								>
									<div
										class="aspect-square w-full overflow-hidden rounded-2xl shadow-[0_18px_40px_-12px_rgb(0_0_0/0.6)] ring-4 transition-transform group-enabled:group-hover:scale-[1.03] {picked !==
											null && right
											? 'ring-(--pop)'
											: 'ring-transparent'}"
									>
										<img src={thumb(song.thumbnail, 400)} alt="" draggable="false" class="h-full w-full object-cover" />
									</div>
									<div class="mt-3 truncate text-lg font-extrabold">{song.title}</div>
									<div class="truncate text-sm font-medium opacity-70">{song.artists}</div>
									{#if picked !== null && right}
										<div
											class="slap absolute -right-4 -top-4 grid size-14 place-items-center rounded-full shadow-lg"
											style="background:var(--pop);color:var(--pop-ink)"
										>
											<HugeiconsIcon icon={Tick02Icon} class="size-7" />
										</div>
									{/if}
								</button>
							{/each}
						</div>
						<div class="mt-10 flex min-h-12 flex-wrap items-center justify-center gap-5">
							{#if picked !== null}
								<p class="pop text-2xl font-black">{pickedRight ? t('recap.guess_right') : t('recap.guess_wrong')}</p>
								<button
									type="button"
									class="pop {BTN}"
									style="--d:2;background:var(--pop);color:var(--pop-ink)"
									onclick={() => go(index + 1)}
								>
									{t('recap.guess_reveal')}<HugeiconsIcon icon={ArrowRight01Icon} class="size-5" />
								</button>
							{/if}
						</div>
					</div>
					{#if pickedRight}<RecapConfetti colors={CONFETTI} />{/if}
				{:else if slide === 'song' && topSong}
					<div class="relative m-auto grid w-full max-w-7xl items-center gap-14 px-24 py-20 md:grid-cols-[auto_minmax(0,1fr)]">
						<div class="relative mx-auto">
							<!-- Sun rays behind the song: painted, still. -->
							<div class="rays pointer-events-none absolute -inset-[45%] -z-10" aria-hidden="true"></div>
							<div class="spin-in" style="--d:3">{@render cover(topSong.song.thumbnail, 'size-[min(46vh,30rem)]')}</div>
							{@render sticker('#1', '-left-[9%] -top-[9%] size-[min(15vh,7.5rem)] rotate-[-12deg] text-[clamp(1.75rem,4.5vh,2.75rem)]', 7)}
						</div>
						<div class={COL}>
							{@render kicker(t('recap.song_kicker'), 1)}
							<p class="rise mt-5 text-xl font-semibold opacity-85" style="--d:2">{t('recap.song_lead')}</p>
							<h2 class="rise mt-2 line-clamp-3 {H2}" style="--d:4;{fit(topSong.song.title)}">{topSong.song.title}</h2>
							<p class="rise mt-3 truncate text-xl font-semibold opacity-85" style="--d:5">{topSong.song.artists}</p>
							<p
								class="rise mt-5 inline-flex rounded-full px-4 py-1.5 text-sm font-extrabold"
								style="--d:6;background:var(--ink);color:var(--bg)"
							>
								{t('recap.song_fact', { plays: plays(topSong.plays), time: listened(topSong.secs, tag) })}
							</p>
							{#if songGrid}
								{@const cols = `repeat(${songGrid.weeks.length},minmax(0,1fr))`}
								<div class="rise mt-8" style="--d:7">
									<p class="text-xs font-extrabold uppercase tracking-[0.18em] opacity-75">{t('recap.song_grid')}</p>
									<!-- 22px a week at most, so a short history doesn't blow up into big squares. -->
									<div class="mt-3 max-w-full" style="width:{songGrid.weeks.length * 22}px" aria-hidden="true">
										<div class="grid gap-x-[3px] text-[11px] font-bold opacity-75" style="grid-template-columns:{cols}">
											{#each songGrid.weeks as w, i (i)}
												<span class="h-4 whitespace-nowrap">{w.month ? fmt({ month: 'short' }).format(w.month) : ''}</span>
											{/each}
										</div>
										<div
											class="mt-1 grid grid-flow-col gap-[3px]"
											style="grid-template-rows:repeat(7,auto);grid-auto-columns:minmax(0,1fr)"
										>
											{#each songGrid.weeks as w, i (i)}
												{#each w.days as n, d (d)}
													<span
														class="aspect-square rounded-[3px]"
														style={n === null ? undefined : `background:${SHADES[heat(n, songGrid.max)]}`}
													></span>
												{/each}
											{/each}
										</div>
									</div>
									<p class="mt-3 flex flex-wrap gap-x-3 text-sm font-bold">
										<span>{t('recap.song_days', { days: long('day', songDays.length) })}</span>
										{#if songGrid.run > 1}
											<span class="opacity-75">{t('recap.song_streak', { days: long('day', songGrid.run) })}</span>
										{/if}
									</p>
								</div>
							{/if}
							<p class="rise mt-8 text-xs font-extrabold uppercase tracking-[0.18em] opacity-75" style="--d:8">
								{t('recap.runners_up')}
							</p>
							<ol class="mt-3 flex flex-col gap-2.5">
								{#each stats.topSongs.slice(1, 5) as s, i (s.song.video_id)}
									<li class="slide-in flex items-center gap-4" style="--d:{9 + i}">
										<span
											class="grid size-8 shrink-0 place-items-center rounded-full text-sm font-black tabular-nums"
											style="background:var(--pop);color:var(--pop-ink)">{i + 2}</span
										>
										<img src={thumb(s.song.thumbnail, 120)} alt="" draggable="false" class="size-12 shrink-0 rounded-md object-cover" />
										<div class="min-w-0 flex-1">
											<div class="truncate font-bold">{s.song.title}</div>
											<div class="truncate text-sm font-medium opacity-75">{s.song.artists}</div>
										</div>
										<span class="shrink-0 text-sm font-bold tabular-nums opacity-80">{plays(s.plays)}</span>
									</li>
								{/each}
							</ol>
						</div>
					</div>
				{:else if slide === 'artist'}
					{@const top = stats.topArtists[0]}
					<!-- Their name, over and over, sliding past behind them. -->
					<div class="pointer-events-none absolute inset-0 flex flex-col justify-around overflow-hidden opacity-[0.12]" aria-hidden="true">
						{#each [false, true] as back (back)}
							<div class="marquee flex w-max text-[clamp(4rem,17vh,12rem)] font-black uppercase leading-none {back ? 'back' : ''}">
								{#each [0, 1] as copy (copy)}
									<span class="whitespace-nowrap pr-[0.4em]">
										{top.name} ✦ {top.name} ✦ {top.name} ✦ {top.name} ✦
									</span>
								{/each}
							</div>
						{/each}
					</div>
					<div class="relative m-auto grid w-full max-w-7xl items-center gap-14 px-24 py-20 md:grid-cols-[auto_minmax(0,1fr)]">
						<div class="pop relative mx-auto" style="--d:3">
							<div class="rounded-full p-[min(1.2vh,0.6rem)]" style="background:var(--ink)">
								{@render cover(artistArt(top), 'size-[min(44vh,29rem)]', true)}
							</div>
							{@render sticker('#1', '-right-[2%] top-[2%] size-[min(14vh,7rem)] rotate-[10deg] text-[clamp(1.75rem,4.5vh,2.75rem)]', 7)}
						</div>
						<div class={COL}>
							{@render kicker(t('recap.artist_kicker'), 1)}
							<p class="rise mt-5 text-xl font-semibold opacity-85" style="--d:2">{t('recap.artist_lead')}</p>
							<h2 class="rise mt-2 line-clamp-3 {H2}" style="--d:4;{fit(top.name)}">{top.name}</h2>
							<p class="rise mt-4 max-w-xl text-lg font-semibold opacity-90" style="--d:5">
								{t('recap.artist_fact', {
									time: listened(top.secs, tag),
									percent: percent.format(stats.secs ? top.secs / stats.secs : 0)
								})}
							</p>
							{#if stats.topArtists.length > 1}
								<ol class="mt-10 flex flex-wrap gap-5">
									{#each stats.topArtists.slice(1, 5) as a, i (a.id ?? a.name)}
										{@const src = artistArt(a)}
										<li class="pop w-24 text-center" style="--d:{7 + i}">
											<div class="relative mx-auto size-20">
												{#if src}
													<img
														src={thumb(src, 160)}
														alt=""
														draggable="false"
														class="h-full w-full rounded-full object-cover object-[center_22%] ring-4 ring-(--ink)"
														onerror={() => (failed = { ...failed, [src]: true })}
													/>
												{:else}
													<div class="grid h-full w-full place-items-center rounded-full ring-4 ring-(--ink)" style="background:var(--ink);color:var(--bg)">
														<HugeiconsIcon icon={UserIcon} class="size-8" />
													</div>
												{/if}
												<span
													class="absolute -left-1 -top-1 grid size-7 place-items-center rounded-full text-sm font-black"
													style="background:var(--pop);color:var(--pop-ink)">{i + 2}</span
												>
											</div>
											<div class="mt-2 truncate text-sm font-bold">{a.name}</div>
										</li>
									{/each}
								</ol>
							{/if}
						</div>
					</div>
				{:else if slide === 'album'}
					{@const top = stats.topAlbums[0]}
					{@render halftone('-right-[8%] -bottom-[20%] size-[60vmin]')}
					<div class="relative m-auto grid w-full max-w-7xl items-center gap-14 px-24 py-20 md:grid-cols-[auto_minmax(0,1fr)]">
						<!-- The sleeve, its record sliding half out and spinning. -->
						<div class="relative mx-auto md:mr-[min(22vh,12rem)]">
							<!-- An explicit size: a square made from an aspect ratio on an absolutely placed
							     box came out oval in WebKit, and an oval spins off its centre. -->
							<div class="record-out absolute inset-y-0 left-[46%] flex items-center" aria-hidden="true">
								<div class="record spin relative size-[min(41vh,27rem)] shrink-0 rounded-full shadow-xl">
									{#if top.thumbnail}
										<!-- Sized, not just inset: an image keeps its own size between insets. -->
										<img
											src={thumb(top.thumbnail, 200)}
											alt=""
											draggable="false"
											class="absolute left-[33%] top-[33%] size-[34%] rounded-full object-cover"
										/>
									{/if}
									<span class="absolute inset-[48.5%] rounded-full" style="background:var(--bg)"></span>
								</div>
							</div>
							<div class="pop relative" style="--d:2">{@render cover(top.thumbnail, 'size-[min(44vh,29rem)]')}</div>
						</div>
						<div class={COL}>
							{@render kicker(t('recap.album_kicker'), 1)}
							<p class="rise mt-5 text-xl font-semibold opacity-85" style="--d:2">{t('recap.album_lead')}</p>
							<h2 class="rise mt-2 line-clamp-3 {H2}" style="--d:4;{fit(top.title)}">{top.title}</h2>
							<p class="rise mt-3 truncate text-xl font-semibold opacity-85" style="--d:5">{top.artist}</p>
							<p
								class="rise mt-5 inline-flex rounded-full px-4 py-1.5 text-sm font-extrabold"
								style="--d:6;background:var(--ink);color:var(--bg)"
							>
								{listened(top.secs, tag)}
							</p>
							{#if stats.topAlbums.length > 1}
								<ol class="mt-10 grid max-w-lg grid-cols-4 gap-4">
									{#each stats.topAlbums.slice(1, 5) as a, i (a.id)}
										<li class="pop min-w-0" style="--d:{7 + i};rotate:{[-4, 3, -2, 4][i]}deg">
											<div class="relative">
												<img
													src={thumb(a.thumbnail, 200)}
													alt=""
													draggable="false"
													class="aspect-square w-full rounded-md object-cover shadow-lg"
												/>
												<span
													class="absolute -left-2 -top-2 grid size-7 place-items-center rounded-full text-sm font-black"
													style="background:var(--pop);color:var(--pop-ink)">{i + 2}</span
												>
											</div>
											<div class="mt-2 truncate text-sm font-bold">{a.title}</div>
										</li>
									{/each}
								</ol>
							{/if}
						</div>
					</div>
				{:else if slide === 'clock' && who}
					{@const peak = clock.indexOf(Math.max(...clock))}
					<div
						class="relative m-auto grid w-full max-w-7xl items-center gap-16 px-24 py-20 md:grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)]"
					>
						<div class={COL}>
							{@render kicker(t('stats.when'))}
							<h2 class="rise mt-5 {H2}" style="--d:1;font-size:clamp(3rem,15cqi,8rem)">
								{t(`stats.persona.${who.part}`)}
							</h2>
							<p class="rise mt-3 text-[clamp(1.25rem,4.5cqi,2rem)] font-extrabold leading-snug" style="--d:2">
								{t(`recap.persona_line.${who.part}`)}
							</p>
							<!-- The hour itself, set like a clock radio. -->
							<div class="rise mt-10 flex flex-wrap items-end gap-x-5 gap-y-1" style="--d:4">
								<span
									class="odometer text-[clamp(3.5rem,14cqi,7rem)] font-bold leading-none tracking-tight"
									style="color:var(--pop)">{hourName(peak)}</span
								>
								<span class="mb-2 text-xs font-extrabold uppercase tracking-[0.18em] opacity-70">
									{t('recap.peak_hour')}
								</span>
							</div>
							<div class="rise mt-6 flex flex-col gap-1 text-lg font-semibold opacity-85" style="--d:5">
								<p>{t(`recap.share_line.${who.part}`, { percent: percent.format(who.share) })}</p>
								{#if weekday}
									<p>
										{t('recap.weekday_line', {
											day: fmt({ weekday: 'long' }).format(new Date(2026, 0, 4 + weekday.day))
										})}
									</p>
								{/if}
							</div>
						</div>
						{#if partSongs.length}
							<div class={COL}>
								<p class="rise text-xs font-extrabold uppercase tracking-[0.18em] opacity-70" style="--d:3">
									{t(`recap.part_songs.${who.part}`)}
								</p>
								<ol class="mt-5 flex flex-col gap-4">
									{#each partSongs as s, i (s.song.video_id)}
										<li class="slide-in flex items-center gap-4" style="--d:{5 + i}">
											<img
												src={thumb(s.song.thumbnail, 200)}
												alt=""
												draggable="false"
												class="size-[clamp(3.5rem,10vh,6rem)] shrink-0 rounded-xl object-cover shadow-[0_12px_30px_-10px_rgb(0_0_0/0.6)]"
											/>
											<div class="min-w-0 flex-1">
												<div class="truncate text-xl font-extrabold">{s.song.title}</div>
												<div class="truncate font-medium opacity-75">{s.song.artists}</div>
											</div>
											<span class="shrink-0 text-sm font-bold tabular-nums opacity-75">{plays(s.plays)}</span>
										</li>
									{/each}
								</ol>
							</div>
						{/if}
					</div>
				{:else if slide === 'type'}
					{@render halftone('-left-[10%] -top-[15%] size-[55vmin]')}
					{@render halftone('-bottom-[20%] -right-[10%] size-[55vmin]')}
					<div class="relative m-auto grid w-full max-w-7xl items-center gap-14 px-24 py-20 md:grid-cols-[auto_minmax(0,1fr)]">
						<div
							class="slap mx-auto grid size-[min(50vh,28rem)] rotate-[-6deg] place-items-center"
							style="--d:1;clip-path:{burst(18, 0.84)};background:var(--pop);color:var(--pop-ink)"
						>
							<span class="px-[16%] text-center text-[clamp(2rem,5.5vh,3.75rem)] font-black leading-[0.95] tracking-[-0.03em]">
								{t(`recap.types.${kind}.name`)}
							</span>
						</div>
						<div class={COL}>
							{@render kicker(t('recap.type_kicker'), 2)}
							<p class="rise mt-6 text-xs font-extrabold uppercase tracking-[0.18em] opacity-70" style="--d:3">
								{t('recap.type_means')}
							</p>
							<p class="rise mt-2 max-w-xl text-[clamp(1.25rem,4cqi,2rem)] font-extrabold leading-snug" style="--d:4">
								{t(`recap.types.${kind}.meaning`)}
							</p>
							<p
								class="rise mt-5 inline-flex max-w-xl rounded-2xl px-4 py-2.5 text-base font-bold leading-snug"
								style="--d:5;background:var(--ink);color:var(--bg)"
							>
								{kindLine}
							</p>
							<p class="rise mt-10 text-xs font-extrabold uppercase tracking-[0.18em] opacity-70" style="--d:6">
								{t('recap.type_all')}
							</p>
							<ul class="mt-3 flex flex-wrap gap-2">
								{#each KINDS as k, i (k)}
									<li
										class="pop rounded-full border-2 px-4 py-1.5 text-sm font-extrabold"
										style="--d:{7 + i};border-color:var(--ink);{k === kind
											? 'background:var(--ink);color:var(--bg)'
											: 'opacity:0.7'}"
									>
										{t(`recap.types.${k}.name`)}
									</li>
								{/each}
							</ul>
						</div>
					</div>
				{:else if slide === 'outro'}
					<RecapConfetti colors={CONFETTI} />
					<div class="relative m-auto grid w-full max-w-7xl items-center gap-14 px-24 py-20 md:grid-cols-[auto_minmax(0,1fr)]">
						<!-- A width of its own: sized from a height, it took the card image's 1080 px as
						     its column's width and crushed the text beside it. -->
						<div class="pop mx-auto aspect-[9/16] w-[min(37vh,22.5rem)] rotate-[-2deg] overflow-hidden rounded-2xl shadow-[0_30px_70px_-15px_rgb(0_0_0/0.7)]" style="--d:1">
							{#if card}
								<img src={card.url} alt={t('recap.card_alt')} class="h-full w-full" draggable="false" />
							{:else}
								<div
									class="grid h-full w-full place-items-center {cardFailed ? '' : 'animate-pulse'}"
									style="background:var(--pop);color:var(--pop-ink)"
								>
									<LogoMark class="size-16 opacity-40" />
								</div>
							{/if}
						</div>
						<div class={COL}>
							{@render kicker(t('recap.outro_kicker', { year }), 2)}
							<h2 class="rise mt-5 {H2}" style="--d:3;{fit(t('recap.outro_title'))}">{t('recap.outro_title')}</h2>
							<p class="rise mt-4 max-w-md text-lg font-medium opacity-80" style="--d:4">{t('recap.outro_body')}</p>
							<div class="rise mt-8 flex flex-wrap gap-3" style="--d:5">
								<button
									type="button"
									class={BTN}
									style="background:var(--pop);color:var(--pop-ink)"
									disabled={!card || !!busy}
									onclick={() => share('save')}
								>
									<HugeiconsIcon icon={Download04Icon} class="size-5" />{t('recap.save_image')}
								</button>
								<button
									type="button"
									class="{BTN} border-2 border-current"
									disabled={!card || !!busy}
									onclick={() => share('copy')}
								>
									<HugeiconsIcon icon={Copy01Icon} class="size-5" />{t('recap.copy_image')}
								</button>
							</div>
							<div class="rise mt-3 flex flex-wrap gap-3" style="--d:6">
								<button
									type="button"
									class="{BTN} border-2 border-current"
									onclick={() => openNewPlaylist(topSongs, playlistName)}
								>
									<HugeiconsIcon icon={PlayListAddIcon} class="size-5" />{t('recap.save_playlist')}
								</button>
								<button
									type="button"
									class="{BTN} border-2 border-current"
									onclick={() => api.playPlaylist(topSongs, 0, undefined, playlistName)}
								>
									<HugeiconsIcon icon={PlayIcon} class="size-5" />{t('recap.play_top')}
								</button>
							</div>
							<button
								type="button"
								class="rise mt-6 inline-flex cursor-pointer items-center gap-1.5 font-bold underline-offset-4 hover:underline"
								style="--d:7"
								onclick={() => ((picked = null), go(0))}
							>
								<HugeiconsIcon icon={RepeatIcon} class="size-4" />{t('recap.again')}
							</button>
						</div>
					</div>
				{/if}
			</section>
		{/key}

		{#each [-1, 1] as dir (dir)}
			<button
				type="button"
				class="absolute top-1/2 z-20 grid size-12 -translate-y-1/2 cursor-pointer place-items-center rounded-full bg-current/10 transition-colors hover:bg-current/20 {dir <
				0
					? 'left-5'
					: 'right-5'} {(dir < 0 ? index === 0 : index === slides.length - 1) ? 'invisible' : ''}"
				style="color:{pal.ink}"
				aria-label={dir < 0 ? t('recap.previous') : t('recap.next')}
				onclick={() => go(index + dir)}
			>
				<HugeiconsIcon icon={dir < 0 ? ArrowLeft01Icon : ArrowRight01Icon} class="size-6" />
			</button>
		{/each}
	{/if}
	<!-- === Chrome, in the current slide's ink: here in every state, so the way out is too. === -->
	<header class="absolute inset-x-0 top-0 z-20 flex h-14 items-center gap-4 px-5" style="color:{error && !stats ? 'var(--foreground)' : pal.ink}">
		<div class="flex shrink-0 items-center gap-2 text-sm font-extrabold">
			<LogoMark class="size-5" />{t('recap.title', { year })}
		</div>
		<nav class="flex min-w-0 flex-1 gap-1.5">
			{#each slides as s, i (s)}
				<button
					type="button"
					class="group flex-1 cursor-pointer py-2"
					aria-label={t('recap.go_to', { n: i + 1 })}
					aria-current={i === index ? 'step' : undefined}
					onclick={() => go(i)}
				>
					<span
						class="block h-1.5 rounded-full transition-colors {i <= index
							? 'bg-current'
							: 'bg-current/25 group-hover:bg-current/45'}"
					></span>
				</button>
			{/each}
		</nav>
		{#if canPlay}
			<!-- The soundtrack's own level, shown while the pointer is over the speaker or the
			     slider has focus. Always mounted and its width kept (docs/UI-PERFORMANCE.md:
			     nothing is inserted under the pointer), so the speaker never moves. -->
			<div class="group/vol flex shrink-0 items-center gap-1">
				<input
					type="range"
					class="range w-24 opacity-0 transition-opacity group-hover/vol:shown group-focus-within/vol:shown"
					style="--pct:{volume}%;--primary:{pal.ink};--muted:color-mix(in oklab, {pal.ink} 25%, transparent)"
					min="0"
					max="100"
					value={volume}
					oninput={(e) => setVolume(Number(e.currentTarget.value))}
					aria-label={t('recap.volume')}
				/>
			<button
				type="button"
				onclick={toggleSound}
				class="grid size-10 shrink-0 cursor-pointer place-items-center rounded-full transition-colors hover:bg-current/15"
				title={sound ? t('recap.sound_off') : t('recap.sound_on')}
				aria-label={sound ? t('recap.sound_off') : t('recap.sound_on')}
				aria-pressed={sound}
			>
				<!-- altIcon/showAlt, not a ternary: `icon` is read once at mount. -->
				<HugeiconsIcon icon={VolumeHighIcon} altIcon={VolumeMute02Icon} showAlt={!sound} class="size-5" />
			</button>
			</div>
		{/if}
		<button
			type="button"
			onclick={close}
			class="grid size-10 shrink-0 cursor-pointer place-items-center rounded-full transition-colors hover:bg-current/15"
			title="{t('recap.close')} (Esc)"
			aria-label={t('recap.close')}
		>
			<HugeiconsIcon icon={Cancel01Icon} class="size-5" />
		</button>
	</header>
</div>

<style>
	/* The Recap's own type: a poster face, whatever the theme sets. Montserrat ships with the app. */
	.recap {
		font-family: 'Montserrat Variable', ui-sans-serif, system-ui, sans-serif;
	}
	.recap :global(.odometer) {
		font-family: 'Oxanium Variable', 'Montserrat Variable', ui-sans-serif, sans-serif;
	}
	.recap :global(.halftone) {
		background-image: radial-gradient(var(--ink) 1.4px, transparent 1.6px);
		background-size: 16px 16px;
		opacity: 0.16;
		mask-image: radial-gradient(closest-side, #000, transparent);
	}
	.recap :global(.rays) {
		background-image: repeating-conic-gradient(var(--ink) 0 5deg, transparent 5deg 15deg);
		opacity: 0.14;
		mask-image: radial-gradient(closest-side, #000 20%, transparent);
	}

	/* --- Entrances, each once. Global inside the view: snippets and the odometer share them.
	   `translate`, `scale` and `rotate` are animated as their own properties, so a piece with a
	   resting tilt keeps it. `--d` is the order the pieces arrive in. --- */
	.recap :global(:is(.rise, .pop, .slap, .drop, .slide-in, .spin-in)) {
		animation-duration: 650ms;
		animation-timing-function: cubic-bezier(0.2, 0.8, 0.2, 1);
		animation-fill-mode: both;
		animation-delay: calc(var(--d, 0) * 80ms);
	}
	.recap :global(.rise) {
		animation-name: recap-rise;
	}
	.recap :global(.pop) {
		animation-name: recap-pop;
		animation-timing-function: cubic-bezier(0.3, 1.5, 0.5, 1);
	}
	.recap :global(.slap) {
		animation-name: recap-slap;
		animation-timing-function: cubic-bezier(0.3, 1.4, 0.5, 1);
		animation-duration: 450ms;
	}
	.recap :global(.drop) {
		animation-name: recap-drop;
		animation-timing-function: cubic-bezier(0.3, 1.45, 0.5, 1);
		animation-duration: 800ms;
	}
	.recap :global(.slide-in) {
		animation-name: recap-slide-in;
	}
	.recap :global(.spin-in) {
		animation-name: recap-spin-in;
		animation-timing-function: cubic-bezier(0.25, 1.3, 0.5, 1);
		animation-duration: 900ms;
	}
	.recap :global(.shake) {
		animation: recap-shake 420ms ease-in-out;
	}
	@keyframes -global-recap-rise {
		from {
			opacity: 0;
			translate: 0 1.5rem;
		}
	}
	@keyframes -global-recap-pop {
		from {
			opacity: 0;
			scale: 0.5;
		}
	}
	@keyframes -global-recap-slap {
		from {
			opacity: 0;
			scale: 2.2;
		}
	}
	@keyframes -global-recap-drop {
		from {
			opacity: 0;
			translate: 0 -0.6em;
		}
	}
	@keyframes -global-recap-slide-in {
		from {
			opacity: 0;
			translate: 3rem 0;
		}
	}
	@keyframes -global-recap-spin-in {
		from {
			opacity: 0;
			scale: 0.3;
			rotate: -200deg;
		}
	}
	@keyframes -global-recap-shake {
		25% {
			translate: -10px 0;
		}
		50% {
			translate: 8px 0;
		}
		75% {
			translate: -5px 0;
		}
	}

	/* --- The two loops, each only while its slide is up. --- */
	.recap :global(.marquee) {
		animation: recap-marquee 40s linear infinite;
	}
	.recap :global(.marquee.back) {
		animation-direction: reverse;
	}
	@keyframes -global-recap-marquee {
		to {
			translate: -50% 0;
		}
	}
	.recap :global(.record) {
		background:
			conic-gradient(
				from 30deg,
				transparent 0 10%,
				rgb(255 255 255 / 0.1) 15%,
				transparent 20% 60%,
				rgb(255 255 255 / 0.1) 65%,
				transparent 70%
			),
			radial-gradient(circle closest-side, transparent 0 34%, #0b0b0b 34.5% 39%, transparent 39.5%),
			repeating-radial-gradient(circle, #141414 0 1.5px, #232323 2px 3.5px);
	}
	.recap :global(.record-out) {
		animation: recap-record-out 1s cubic-bezier(0.2, 0.8, 0.2, 1) 350ms both;
	}
	.recap :global(.spin) {
		animation: recap-spin 4s linear infinite;
	}
	@keyframes -global-recap-record-out {
		from {
			translate: -32% 0;
		}
	}
	@keyframes -global-recap-spin {
		to {
			rotate: 360deg;
		}
	}

	@media (prefers-reduced-motion: reduce) {
		.recap :global(:is(.rise, .pop, .slap, .drop, .slide-in, .spin-in, .shake, .marquee, .record-out, .spin)) {
			animation: none;
		}
	}
</style>

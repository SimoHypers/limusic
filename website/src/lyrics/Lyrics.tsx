import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowLeft01Icon,
  ArrowUpRight01Icon,
  Mic01Icon,
  MusicNote01Icon,
  PencilEdit02Icon,
  Refresh01Icon,
  Search01Icon,
  TouchInteraction01Icon,
  UserAdd01Icon,
} from '@hugeicons/core-free-icons'

import DriftWall, { type Tile } from '@/components/DriftWall'
import { Big, Button, Dot, Footer, Nav, Rise } from '@/components/Site'
import { useSeen } from '@/lib/seen'
import { HANDLE, songsOf, useApi, type Entry, type Period, type Profile, type Song, type Work } from './api'

const count = (n: number, one: string, many: string) => `${n.toLocaleString('en')} ${n === 1 ? one : many}`
const ordinal = (n: number) => {
  const suffix = { one: 'st', two: 'nd', few: 'rd', other: 'th' } as const
  return `${n}${suffix[new Intl.PluralRules('en', { type: 'ordinal' }).select(n) as keyof typeof suffix]}`
}
const month = (unix: number) =>
  new Date(unix * 1000).toLocaleDateString('en', { month: 'long', year: 'numeric' })
const day = (unix: number) => new Date(unix * 1000).toLocaleDateString('en', { month: 'short', day: 'numeric' })

/* A headline word. `glue` sits it against the word before (punctuation), `href` makes it a link,
   `dot` is the headline's full stop. */
type Word = { text: string; href?: string; glue?: boolean; tone?: string; dot?: boolean }

const words = (s: string): Word[] => s.split(' ').map(text => ({ text }))
/* For an empty board, or a server that didn't answer. */
const SLOGAN = 'Synced by the people who listen'
const DOT: Word = { text: '.', glue: true, dot: true }

/* First, second and third in the headline: the two greens of the slice, then the page's own pale. */
const TONES = ['var(--color-lime)', 'var(--color-pale)', 'var(--color-pulp)']

/* "Synced by a, b, and c.", the credit line under the lyrics in the app, with the board's top
   three as the names. Each name links to its profile and sings in its own colour. */
function credit(entries: Entry[]): Word[] {
  const out = words('Synced by')
  const names = entries.slice(0, 3).map(e => e.handle)
  let n = 0
  for (const p of new Intl.ListFormat('en', { type: 'conjunction' }).formatToParts(names)) {
    if (p.type === 'element') out.push({ text: p.value, href: `?u=${encodeURIComponent(p.value)}`, tone: TONES[n++] })
    else for (const tok of p.value.split(/(,)|\s+/).filter(Boolean)) out.push({ text: tok, glue: tok === ',' })
  }
  out.push(DOT)
  return out
}

/* One word of the headline, filling left to right like a sung word in the app's lyrics view.
   `at` is when it should start, counted from when the headline first drew. A word that arrives
   later (the names, once the board answers) takes off the time already gone, so the line keeps
   its pace instead of pausing for the network. */
function SweepWord({ word, at, d, born }: { word: Word; at: number; d: number; born: number }) {
  const [inserted] = useState(() => performance.now())
  if (word.dot) return <Dot glide="sans" />
  const style = {
    '--t': `${Math.max(0, at - (inserted - born))}ms`,
    '--d': `${d}ms`,
    ...(word.tone && { '--sung': word.tone }),
  } as CSSProperties
  const span = (
    <span className="sweep-word" style={style}>
      {word.text}
    </span>
  )
  return (
    <>
      {word.glue ? null : ' '}
      {word.href ? (
        <a
          href={word.href}
          style={{ textDecorationColor: word.tone }}
          className="decoration-[0.05em] underline-offset-[0.1em] hover:underline"
        >
          {span}
        </a>
      ) : (
        span
      )}
    </>
  )
}

/* When each word of a line starts and how long it takes: roughly how long it takes to say,
   punctuation a blink. Returns the times from the line's start, and the line's length. */
function timing(line: Word[]) {
  let t = 0
  const out = line.map(w => {
    const d = w.glue ? 60 : 140 + w.text.length * 45
    const at = t
    t += d + (w.glue ? 0 : 40)
    return { at, d }
  })
  return { words: out, length: t }
}

/* A line of SweepWords, starting `start` ms in. Inside a `.sweep-wait` it holds until the class
   goes. */
function SweepLine({ line, start = 0 }: { line: Word[]; start?: number }) {
  const [born] = useState(() => performance.now())
  return (
    <>
      {timing(line).words.map(({ at, d }, i) => (
        <SweepWord key={i} word={line[i]} at={300 + start + at} d={d} born={born} />
      ))}
    </>
  )
}

/* YouTube's thumbnail for a video id, as the app's review page does (`coverOf`): free for us,
   about 10 KB a cover for the visitor, and sent with no referrer. 16:9, so the middle square is
   cropped, which is the whole cover for a song. Taken from the id rather than the filed title,
   so a wrong title still sits beside the real song's cover. */
const coverOf = (id: string) => (/^[\w-]{11}$/.test(id) ? `https://i.ytimg.com/vi/${id}/mqdefault.jpg` : null)

/* Fewer covers than this and the wall would mostly repeat itself, so the hero goes without. */
const MIN_WALL = 4

/* The top of both pages: the text on the left, a wall of covers running off the right side (under the
   text on a phone). `tiles` null is still loading: the room for the wall is kept so the text doesn't
   jump when it comes. */
function Hero({ tiles, external, children }: { tiles: Tile[] | null; external?: boolean; children: ReactNode }) {
  const split = tiles === null || tiles.length >= MIN_WALL
  return (
    <section className="field crimson relative overflow-clip">
      <div
        className={`wrap pointer-events-none relative z-10 pt-28 ${
          split ? 'lg:flex lg:min-h-[min(52rem,100dvh)] lg:items-center lg:pt-24 lg:pb-12' : 'pb-16 sm:pt-36 lg:pb-24'
        }`}
      >
        <div className={`pointer-events-auto ${split ? 'lg:w-[54%]' : 'max-w-5xl'}`}>{children}</div>
      </div>
      {split && (
        <div className="mt-12 h-80 sm:h-[28rem] lg:absolute lg:top-16 lg:right-0 lg:bottom-0 lg:mt-0 lg:h-auto lg:w-[46%]">
          {tiles && <DriftWall items={tiles} external={external} />}
        </div>
      )}
    </section>
  )
}

/* `className` sets the size and the fallback letter's size, `px` the image's intrinsic size. */
function Avatar({ url, handle, className, px }: { url: string | null; handle: string; className: string; px: number }) {
  const [broken, setBroken] = useState(false)
  if (!url || broken)
    return (
      <span
        aria-hidden
        className={`flex shrink-0 items-center justify-center rounded-full bg-pop font-bold text-on-pop uppercase ${className}`}
      >
        {handle[0]}
      </span>
    )
  return (
    <img
      src={url}
      alt=""
      width={px}
      height={px}
      loading="lazy"
      onError={() => setBroken(true)}
      className={`shrink-0 rounded-full bg-text/10 object-cover ${className}`}
    />
  )
}

const LINE =
  'inline-flex h-12 items-center gap-2 rounded-full border-2 border-line px-6 font-semibold transition-colors hover:bg-text/10'

function Retry({ onRetry }: { onRetry: () => void }) {
  return (
    <div className="py-16">
      <p className="text-xl text-dim">The lyrics server didn’t answer. It may be busy, try again in a minute.</p>
      <button
        type="button"
        onClick={onRetry}
        className={`mt-6 ${LINE}`}
      >
        <HugeiconsIcon icon={Refresh01Icon} size={16} strokeWidth={2} />
        Try again
      </button>
    </div>
  )
}

const PERIODS: { id: Period; label: string }[] = [
  { id: 'all', label: 'All time' },
  { id: 'month', label: 'This month' },
  { id: 'week', label: 'This week' },
]

/* "8 songs, 2 edits", leaving out a count that is zero. */
const work = (e: { songs: number; edits: number }) =>
  [e.songs && count(e.songs, 'song', 'songs'), e.edits && count(e.edits, 'edit', 'edits')].filter(Boolean).join(', ')

const Points = ({ n }: { n: number }) => (
  <span className="whitespace-nowrap">
    <span className="font-semibold tabular-nums">{n.toLocaleString('en')}</span>{' '}
    <span className="text-dim">{n === 1 ? 'point' : 'points'}</span>
  </span>
)

/* How many covers a card shows: eight on the first, six on the others. */
const SHELF = [8, 6, 6]

/* The top three, each on a card of the songs they worked on. A place nobody holds yet stays open and
   points at how to take it. Fewer songs than places go round again. `songs` is null until they are
   read. */
function Podium({ entries, songs }: { entries: Entry[]; songs: Song[] | null }) {
  return (
    <ol className="grid grid-cols-2 gap-3 sm:gap-5 lg:grid-cols-[1.3fr_1fr_1fr]">
      {SHELF.map((n, i) => {
        const e = entries[i]
        const lead = i === 0
        if (!e)
          return (
            <li key={i}>
              <a
                href="#sync"
                className="flex h-full min-h-64 flex-col items-center justify-center gap-4 rounded-3xl border-2 border-dashed border-line p-5 text-center text-dim transition-colors hover:border-pop hover:text-text"
              >
                <HugeiconsIcon icon={UserAdd01Icon} size={34} strokeWidth={1.8} />
                <span>
                  <span className="block text-xl font-semibold text-text">{ordinal(i + 1)} is still open</span>
                  Take it
                </span>
              </a>
            </li>
          )
        const covers = (songs ?? []).filter(s => s.handle === e.handle).flatMap(s => coverOf(s.video_id) ?? [])
        return (
          <li key={e.handle} className={lead ? 'max-lg:col-span-2' : ''}>
            <a
              href={`?u=${encodeURIComponent(e.handle)}`}
              className={`field ${lead ? 'crimson' : 'plum'} group flex h-full flex-col overflow-clip rounded-3xl`}
            >
              {/* One picture under the pointer: the covers grow together, not each in its own place. */}
              <span
                aria-hidden
                className={`shrink-0 overflow-clip lg:h-64 ${lead ? 'h-44 sm:h-80 md:h-56' : 'h-28 sm:h-52'}`}
              >
                <span
                  className={`grid size-full grid-rows-2 transition-[scale] duration-[1200ms] ease-out group-hover:scale-[1.06] ${
                    lead ? 'grid-cols-4 md:max-lg:grid-cols-8 md:max-lg:grid-rows-1' : 'grid-cols-3'
                  }`}
                >
                  {Array.from({ length: n }, (_, c) => (
                    <span key={c} className="bg-text/8">
                      {covers.length > 0 && (
                        <img
                          src={covers[c % covers.length]}
                          alt=""
                          referrerPolicy="no-referrer"
                          className="size-full object-cover"
                        />
                      )}
                    </span>
                  ))}
                </span>
              </span>
              <span className={`relative flex flex-1 flex-col ${lead ? 'px-5 pb-6 sm:px-8 sm:pb-8' : 'px-4 pb-5 sm:px-6 sm:pb-7'}`}>
                <span className="flex items-end justify-between">
                  <Avatar
                    url={e.avatar_url}
                    handle={e.handle}
                    px={112}
                    className={`shadow-[0_0_0_6px_var(--ground)] ${
                      lead ? '-mt-10 size-22 text-4xl sm:-mt-12 sm:size-28 sm:text-6xl' : '-mt-7 size-14 text-2xl sm:-mt-10 sm:size-22 sm:text-5xl'
                    }`}
                  />
                  <span className={`display text-pop ${lead ? 'text-5xl sm:text-7xl' : 'text-3xl sm:text-5xl'}`}>{ordinal(e.rank)}</span>
                </span>
                <span
                  className={`display mt-5 block truncate pb-[0.14em] decoration-pop decoration-[0.06em] underline-offset-[0.1em] group-hover:underline ${
                    lead ? 'text-[clamp(2.25rem,4vw,3.75rem)]' : 'text-[clamp(1.5rem,2.8vw,2.5rem)]'
                  }`}
                >
                  {e.handle}
                </span>
                <span className="mt-auto flex flex-wrap items-center gap-x-5 gap-y-1.5 pt-3 sm:text-lg">
                  <Points n={e.score} />
                  {e.songs > 0 && (
                    <span className="flex items-center gap-1.5 text-dim">
                      <HugeiconsIcon icon={MusicNote01Icon} size={18} strokeWidth={2} />
                      {count(e.songs, 'song', 'songs')}
                    </span>
                  )}
                  {e.edits > 0 && (
                    <span className="flex items-center gap-1.5 text-dim">
                      <HugeiconsIcon icon={PencilEdit02Icon} size={18} strokeWidth={2} />
                      {count(e.edits, 'edit', 'edits')}
                    </span>
                  )}
                </span>
              </span>
            </a>
          </li>
        )
      })}
    </ol>
  )
}

/* A row turns lime under the pointer, and what is on it follows. */
const ROW =
  'transition-colors duration-200 hover:bg-lime hover:text-ink hover:[--dim:#2c3b0c] focus-visible:outline-offset-[-3px]'

/* Fourth place down. */
function Row({ e }: { e: Entry }) {
  return (
    <li className="border-b border-line">
      <a
        href={`?u=${encodeURIComponent(e.handle)}`}
        className={`grid min-h-20 grid-cols-[2.75rem_1fr_auto] items-center gap-x-3 py-3 sm:grid-cols-[4.5rem_1fr_14rem_9rem] sm:px-4 ${ROW}`}
      >
        <span className="display text-3xl tabular-nums sm:text-4xl">{e.rank}</span>
        <span className="flex min-w-0 items-center gap-4">
          <Avatar url={e.avatar_url} handle={e.handle} className="size-11 text-lg" px={44} />
          <span className="min-w-0">
            <span className="block truncate text-lg font-semibold sm:text-xl">{e.handle}</span>
            <span className="block text-sm text-dim sm:hidden">{work(e)}</span>
          </span>
        </span>
        <span className="hidden text-dim sm:block">{work(e)}</span>
        <span className="text-right">
          <Points n={e.score} />
        </span>
      </a>
    </li>
  )
}

const STEPS = [
  'Play a song in Limusic for desktop and open its lyrics.',
  'Click the source under the lyrics, choose Sync these lyrics, and tap along with each word.',
  'Link Discord or GitHub in Settings, Contributing, and your name goes up on this board.',
]

/* The steps as lyric lines, sung one after another like a song, once, when they scroll into view. */
function SungLines({ lines }: { lines: string[] }) {
  const [ref, go] = useSeen<HTMLOListElement>('0px 0px -25% 0px')
  let start = 0
  return (
    <ol
      ref={ref}
      className={`space-y-7 text-[clamp(1.5rem,2.3vw,2.25rem)] leading-tight font-semibold tracking-tight [--unsung:rgb(22_6_12/0.3)] ${
        go ? '' : 'sweep-wait'
      }`}
    >
      {lines.map(l => {
        const line = words(l)
        const at = start
        start += timing(line).length + 300
        return (
          <li key={l}>
            <SweepLine line={line} start={at} />
          </li>
        )
      })}
    </ol>
  )
}

/* An invented line for the visitor to sync: one tap per word. */
const DEMO = 'Every word lands right where you tap'.split(' ')
const stamp = (ms: number) => `${Math.floor(ms / 60000)}:${((ms / 1000) % 60).toFixed(2).padStart(5, '0')}`

function TapAlong() {
  // When each word was tapped, from performance.now().
  const [taps, setTaps] = useState<number[]>([])
  const done = taps.length === DEMO.length
  return (
    <div className="field ink rounded-2xl p-6 sm:p-10 lg:p-14">
      <p className="text-lg text-dim" aria-live="polite">
        {done ? 'That’s syncing. Do it to a real song in Limusic and it counts.' : 'Try it here: tap once for each word, in time.'}
      </p>
      <p className="display mt-6 flex flex-wrap gap-x-[0.24em] gap-y-3 text-[clamp(2.5rem,6.4vw,7rem)]">
        {DEMO.map((w, i) => (
          <span key={i} className="flex flex-col">
            <span
              className={
                i < taps.length
                  ? 'tap-word'
                  : i === taps.length
                    ? 'text-text/45 underline decoration-pop decoration-[0.06em] underline-offset-[0.12em]'
                    : 'text-text/30'
              }
            >
              {w}
            </span>
            <span className="mt-3 h-5 font-mono text-sm leading-5 font-bold tracking-normal text-pop tabular-nums sm:text-base">
              {i < taps.length ? stamp(taps[i] - taps[0]) : ''}
            </span>
          </span>
        ))}
      </p>
      <button
        type="button"
        onClick={() => {
          const now = performance.now()
          // Finished, or back after more than a pause between words: this tap starts the line over.
          setTaps(t => (t.length === DEMO.length ? [] : t.length && now - t[t.length - 1] > 5000 ? [now] : [...t, now]))
        }}
        className="mt-6 inline-flex h-16 min-w-48 touch-manipulation items-center justify-center gap-3 rounded-full bg-pop px-8 text-xl font-semibold text-on-pop transition-transform duration-100 select-none active:scale-95"
      >
        <HugeiconsIcon icon={TouchInteraction01Icon} altIcon={Refresh01Icon} showAlt={done} size={24} strokeWidth={2} />
        {done ? 'Start over' : taps.length ? 'Tap' : 'Tap to start'}
      </button>
    </div>
  )
}

/* The server's scoring defaults (POINTS_* and VOTE_POINTS_* in its README); keep in step if they
   change on the VPS. */
const SCORING: { n: string; what: string; gain: boolean }[] = [
  { n: '+20', what: 'at most for a song nobody had synced: a point for every 25 words you time', gain: true },
  { n: '+3', what: 'for an edit to someone else’s lyric, less on a very short song', gain: true },
  { n: '+20', what: 'at most from listeners’ votes on one lyric, and −10 at worst', gain: true },
  { n: '−2', what: 'for a lyric that is rejected', gain: false },
  { n: '−5', what: 'for one taken down, which also loses what it earned', gain: false },
]

function Scoring() {
  return (
    <section className="field pulp py-20 lg:py-32">
      <div className="wrap">
        <Big lines={['What it earns']} className="text-[clamp(3rem,7.4vw,7.5rem)]" />
        <ul className="mt-12 grid gap-x-8 gap-y-10 sm:grid-cols-2 lg:mt-16 lg:grid-cols-5">
          {SCORING.map((s, i) => (
            <li key={i} className="border-t-2 border-text pt-4 max-sm:grid max-sm:grid-cols-[7rem_1fr] max-sm:items-start max-sm:gap-4">
              <span className={`display block text-6xl tabular-nums lg:text-7xl ${s.gain ? 'text-pop' : ''}`}>{s.n}</span>
              <p className="leading-snug text-dim sm:mt-4">{s.what}</p>
            </li>
          ))}
        </ul>
        <p className="mt-12 max-w-2xl text-xl leading-relaxed">
          Until you link an account your lyrics still count, just without your name on them.
        </p>
      </div>
    </section>
  )
}

/* Rows on the board before "Show more", podium included; each click adds as many again. */
const PAGE = 20

function Board() {
  const [period, setPeriod] = useState<Period>('all')
  const [shown, setShown] = useState(PAGE)
  const [attempt, setAttempt] = useState(0)
  const load = useApi<{ entries: Entry[] }>(`/v1/leaderboard?period=${period}&limit=100`, attempt)
  // The headline credits the all-time top three and the wall shows the songs of the all-time top
  // five, each cover crediting who synced it. Both are fixed by the first good all-time answer, so
  // they don't follow the period switch, and a failed first answer doesn't stop a retry filling
  // them. Until then the headline waits on "Synced by" while the all-time board loads, and says the
  // slogan otherwise (server down, or "This month" picked first), as it does for an empty board.
  const [top, setTop] = useState<Entry[] | null>(null)
  if (!top && period === 'all' && load.state === 'ok') setTop(load.data.entries)
  const waiting = !top && period === 'all' && load.state === 'loading'
  const line = useMemo(
    () => (top?.length ? credit(top) : waiting ? words('Synced by') : [...words(SLOGAN), DOT]),
    [top, waiting],
  )
  // The songs of everybody the page shows covers of: the wall's five and whoever is on the podium.
  // Each is read once, however often the period changes.
  const [songs, setSongs] = useState<Song[] | null>(null)
  const asked = useRef(new Set<string>())
  const podium = load.state === 'ok' ? load.data.entries.slice(0, 3) : []
  const want = [...(top ?? []).slice(0, 5), ...podium].map(e => e.handle).join(' ')
  useEffect(() => {
    const fresh = [...new Set(want.split(' '))].filter(h => h && !asked.current.has(h))
    if (!fresh.length) return
    for (const h of fresh) asked.current.add(h)
    songsOf(fresh).then(more => setSongs(had => [...(had ?? []), ...more]))
  }, [want])
  const tiles = useMemo(() => {
    if (!top || !songs) return null
    const wall = new Set(top.slice(0, 5).map(e => e.handle))
    const seen = new Set<string>()
    const out: Tile[] = []
    for (const s of songs) {
      const image = coverOf(s.video_id)
      if (!image || !wall.has(s.handle) || seen.has(s.video_id)) continue
      seen.add(s.video_id)
      out.push({ image, href: `?u=${encodeURIComponent(s.handle)}`, label: `Synced by ${s.handle}` })
    }
    return out.slice(0, 40)
  }, [top, songs])

  return (
    <>
      <Hero tiles={top?.length ? tiles : waiting ? null : []}>
        <h1 className="display min-h-[1.8em] text-[clamp(3rem,6.4vw,7rem)] [overflow-wrap:anywhere]">
          <SweepLine line={line} />
        </h1>
        <p className="mt-7 max-w-[32rem] text-xl leading-relaxed text-dim">
          The word-by-word lyrics in Limusic are written and timed by its listeners. Every lyric that
          gets approved, and every vote it earns, counts here.
        </p>
        <Button href="#sync" className="mt-8">
          <HugeiconsIcon icon={Mic01Icon} size={22} strokeWidth={2.2} />
          Get on the board
        </Button>
      </Hero>

      <section className="field ink py-20 lg:py-32" aria-label="Leaderboard">
        <div className="wrap">
          <Big lines={['The board']} className="text-[clamp(3.5rem,10.4vw,11rem)]" />
          <div className="mt-10 mb-14 flex flex-wrap items-center justify-between gap-4 lg:mb-20">
            <div className="flex max-sm:w-full" role="group" aria-label="Period">
              {PERIODS.map(p => (
                <button
                  key={p.id}
                  type="button"
                  aria-pressed={period === p.id}
                  onClick={() => {
                    setPeriod(p.id)
                    setShown(PAGE)
                  }}
                  className={`h-12 rounded-full px-5 font-semibold transition-colors max-sm:flex-1 max-sm:px-2 ${
                    period === p.id ? 'bg-text text-ground' : 'text-dim hover:text-text'
                  }`}
                >
                  {p.label}
                </button>
              ))}
            </div>
            <form method="get" action="./" role="search" className="relative w-full sm:w-auto">
              <HugeiconsIcon
                icon={Search01Icon}
                size={20}
                strokeWidth={2}
                className="pointer-events-none absolute top-1/2 left-4 -translate-y-1/2 text-dim"
              />
              <input
                name="u"
                required
                pattern="[A-Za-z0-9_]{3,20}"
                title="3 to 20 letters, digits or underscores"
                placeholder="Find a contributor"
                aria-label="Find a contributor by name"
                autoComplete="off"
                spellCheck={false}
                className="h-12 w-full rounded-full border-2 border-line bg-transparent pr-5 pl-12 outline-none placeholder:text-dim focus-visible:border-pop sm:w-72"
              />
            </form>
          </div>

          {load.state === 'error' || load.state === 'missing' ? (
            <Retry onRetry={() => setAttempt(a => a + 1)} />
          ) : load.state === 'loading' ? (
            <ol aria-busy className="border-t border-line">
              {Array.from({ length: 6 }, (_, i) => (
                <li key={i} className="flex h-20 items-center gap-4 border-b border-line sm:px-4">
                  <span className="h-6 w-8 rounded bg-text/10" />
                  <span className="size-11 rounded-full bg-text/10" />
                  <span className="h-4 w-40 rounded bg-text/10" />
                  <span className="ml-auto h-4 w-20 rounded bg-text/10" />
                </li>
              ))}
            </ol>
          ) : load.data.entries.length === 0 ? (
            <p className="max-w-3xl border-t border-line py-16 text-2xl leading-snug text-dim">
              {period === 'all'
                ? 'Nobody is on the board yet.'
                : `No points yet this ${period}. The first lyric approved this ${period} puts its author on top.`}
            </p>
          ) : (
            <>
              <Podium entries={load.data.entries} songs={songs} />
              {load.data.entries.length > 3 && (
                <ol className="mt-6 lg:mt-10">
                  {load.data.entries.slice(3, shown).map(e => (
                    <Row key={e.handle} e={e} />
                  ))}
                </ol>
              )}
              {load.data.entries.length > shown && (
                <button type="button" onClick={() => setShown(n => n + PAGE)} className={`mt-10 ${LINE}`}>
                  Show more
                </button>
              )}
            </>
          )}
        </div>
      </section>

      <section id="sync" className="field lime py-20 lg:py-32">
        <div className="wrap">
          <div className="grid gap-x-16 gap-y-12 lg:grid-cols-2">
            <Big lines={['Get on', 'the board']} />
            <SungLines lines={STEPS} />
          </div>
          <Rise className="mt-14 lg:mt-20">
            <TapAlong />
          </Rise>
        </div>
      </section>
      <Scoring />
    </>
  )
}

/* "Synced 38 songs and made 12 edits." with the figures lit and the words around them dim,
   like the sung and unsung parts of a lyric line. */
function Summary({ p }: { p: Profile }) {
  const lit = (s: string) => <span className="whitespace-nowrap text-text">{s}</span>
  const work: ReactNode =
    p.songs && p.edits ? (
      <>Synced {lit(count(p.songs, 'song', 'songs'))} and made {lit(count(p.edits, 'edit', 'edits'))}.</>
    ) : p.songs ? (
      <>Synced {lit(count(p.songs, 'song', 'songs'))}.</>
    ) : p.edits ? (
      <>Made {lit(count(p.edits, 'edit', 'edits'))} to synced lyrics.</>
    ) : (
      <>No lyrics live yet.</>
    )
  return (
    <p className="mt-8 max-w-2xl text-2xl leading-snug font-semibold tracking-tight text-balance text-dim sm:text-3xl sm:leading-snug">
      <span className="block">{work}</span>
      <span className="block">
        {p.score > 0 ? (
          <>
            {lit(count(p.score, 'point', 'points'))}, {lit(ordinal(p.rank))} on the board.
          </>
        ) : (
          <>No points yet.</>
        )}
      </span>
    </p>
  )
}

/* A song's cover beside its row, or a note when there is none. */
function Cover({ id }: { id: string }) {
  const [broken, setBroken] = useState(false)
  const src = coverOf(id)
  return (
    <span className="flex size-16 shrink-0 items-center justify-center overflow-hidden rounded-lg bg-text/10 text-dim">
      {broken || !src ? (
        <HugeiconsIcon icon={MusicNote01Icon} size={24} strokeWidth={1.8} />
      ) : (
        <img
          src={src}
          alt=""
          width={64}
          height={64}
          loading="lazy"
          decoding="async"
          referrerPolicy="no-referrer"
          onError={() => setBroken(true)}
          className="size-full object-cover"
        />
      )}
    </span>
  )
}

function Recent({ items }: { items: Work[] }) {
  if (items.length === 0) return null
  const groups: { label: string; items: Work[] }[] = []
  for (const w of items) {
    const label = month(w.at)
    if (groups.at(-1)?.label !== label) groups.push({ label, items: [] })
    groups.at(-1)!.items.push(w)
  }
  return (
    <section className="field ink py-20 lg:py-32">
      <div className="wrap">
        <Big lines={['Recent lyrics']} className="text-[clamp(3rem,7.4vw,7.5rem)]" />
        {groups.map(g => (
          <div key={g.label} className="mt-12 gap-x-16 lg:mt-16 lg:grid lg:grid-cols-[14rem_minmax(0,1fr)]">
            <h3 className="mb-4 text-xl font-semibold lg:pt-6">{g.label}</h3>
            <ul className="border-t border-line">
              {g.items.map((w, i) => (
                <li key={`${w.video_id}-${w.at}-${i}`} className="border-b border-line">
                  {/* The title is what the author filed with the lyric. The link goes by video id,
                      so the song it opens is the real one whatever the title says. */}
                  <a
                    href={`https://music.youtube.com/watch?v=${encodeURIComponent(w.video_id)}`}
                    target="_blank"
                    rel="noreferrer nofollow ugc"
                    className={`grid grid-cols-[auto_1fr_auto] items-center gap-x-4 py-3 sm:gap-x-5 sm:px-4 ${ROW}`}
                  >
                    <Cover id={w.video_id} />
                    <span className="min-w-0">
                      <span className="block truncate text-lg font-semibold sm:text-xl" title={w.title}>
                        {w.title}
                      </span>
                      <span className="block truncate text-dim" title={w.artist}>
                        {w.artist}
                      </span>
                    </span>
                    <span className="flex items-center gap-4 text-right">
                      <span>
                        <span className="block font-medium">{w.kind === 'new' ? 'Synced' : 'Edited'}</span>
                        <span className="block text-sm text-dim">{day(w.at)}</span>
                      </span>
                      <HugeiconsIcon
                        icon={ArrowUpRight01Icon}
                        size={20}
                        strokeWidth={2}
                        className="max-sm:hidden"
                        aria-label="Opens on YouTube Music"
                      />
                    </span>
                  </a>
                </li>
              ))}
            </ul>
          </div>
        ))}
      </div>
    </section>
  )
}

function ProfilePage({ handle }: { handle: string }) {
  const valid = HANDLE.test(handle)
  const [attempt, setAttempt] = useState(0)
  const load = useApi<Profile>(`/v1/users/${encodeURIComponent(valid ? handle : '_')}`, attempt)
  const found = valid && load.state === 'ok' ? load.data : null
  // Their songs for the wall, each cover opening the song like the rows below.
  const tiles = useMemo(() => {
    const out: Tile[] = []
    const seen = new Set<string>()
    for (const w of found?.recent ?? []) {
      const image = coverOf(w.video_id)
      if (!image || seen.has(w.video_id)) continue
      seen.add(w.video_id)
      out.push({ image, href: `https://music.youtube.com/watch?v=${encodeURIComponent(w.video_id)}`, label: w.title })
    }
    return out
  }, [found])

  useEffect(() => {
    document.title = found ? `${found.handle} on Limusic Lyrics` : 'Limusic Lyrics'
  }, [found])

  const back = (
    <a href="./" className="inline-flex items-center gap-2 text-lg font-semibold decoration-pop decoration-2 underline-offset-4 hover:underline">
      <HugeiconsIcon icon={ArrowLeft01Icon} size={20} strokeWidth={2.2} />
      The board
    </a>
  )

  if (found)
    return (
      <>
        <Hero tiles={tiles} external>
          {back}
          <header className="mt-10">
            <Avatar url={found.avatar_url} handle={found.handle} className="size-24 text-5xl sm:size-32 sm:text-7xl" px={128} />
            <h1 className="display mt-7 text-[clamp(3rem,6.8vw,7.5rem)] [overflow-wrap:anywhere]">
              {found.handle}
              <Dot glide="sans" />
            </h1>
          </header>
          <Summary p={found} />
          <p className="mt-4 text-lg text-dim">Joined {month(found.joined_at)}</p>
        </Hero>
        <Recent items={found.recent} />
      </>
    )

  return (
    <section className="field crimson min-h-dvh pt-28 pb-20 sm:pt-36">
      <div className="wrap">
        {back}
        {!valid || load.state === 'missing' ? (
          <>
            <Big as="h1" lines={['No one', 'by that name']} className="mt-10 text-[clamp(3rem,9vw,9rem)]" />
            <p className="mt-8 max-w-xl text-xl leading-relaxed text-dim">
              A contributor shows up here once they link Discord or GitHub in Limusic. Check the spelling, or find
              them on the{' '}
              <a href="./" className="text-text underline underline-offset-4">
                leaderboard
              </a>
              .
            </p>
          </>
        ) : load.state === 'error' ? (
          <Retry onRetry={() => setAttempt(a => a + 1)} />
        ) : (
          <div aria-busy className="mt-10">
            <span className="block size-24 rounded-full bg-text/10 sm:size-32" />
            <span className="mt-7 block h-[clamp(2.5rem,6vw,6rem)] w-[min(30rem,80%)] rounded-xl bg-text/10" />
          </div>
        )}
      </div>
    </section>
  )
}

export default function Lyrics() {
  const handle = new URLSearchParams(location.search).get('u')?.trim()
  return (
    <>
      <Nav home="../" />
      <main>{handle ? <ProfilePage handle={handle} /> : <Board />}</main>
      <Footer home="../" />
    </>
  )
}

import { useEffect, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { NextIcon, PauseIcon, PlayIcon, PreviousIcon, UserMultipleIcon } from '@hugeicons/core-free-icons'
import { Big, Rise } from '@/components/Site'
import { still, useOnScreen } from '@/lib/seen'
import slowBurn from '@/assets/cover-golden-hour.webp'
import greenLight from '@/assets/cover-melodrama.webp'
import melancholy from '@/assets/cover-plastic-beach.webp'

/* `tint` is the ground the app gives the player for that cover. */
const SONGS = [
  { title: 'Slow Burn', artist: 'Kacey Musgraves', secs: 246, cover: slowBurn, tint: '#0c4a68' },
  { title: 'Green Light', artist: 'Lorde', secs: 234, cover: greenLight, tint: '#1f2f7d' },
  { title: 'On Melancholy Hill', artist: 'Gorillaz', secs: 233, cover: melancholy, tint: '#0b2b4f' },
]
const PEOPLE = ['You', 'Mika']
const clock = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`

type Room = { song: number; at: number; playing: boolean; said: string }

function Player({ who, room, act }: { who: number; room: Room; act: (what: 'toggle' | 'next' | 'previous') => void }) {
  const song = SONGS[room.song]
  const button = 'flex size-10 sm:size-12 items-center justify-center rounded-full transition-[scale,background-color] duration-200 hover:bg-white/15 active:scale-90'
  return (
    <div
      className="relative overflow-hidden rounded-2xl p-3 text-white shadow-[0_36px_70px_-24px_rgb(22_6_12/0.7)] transition-colors duration-700 sm:rounded-3xl sm:p-5"
      style={{ backgroundColor: song.tint }}
    >
      <p className="mb-3 flex items-center gap-2.5 font-semibold sm:mb-4">
        <span
          className="flex size-8 items-center justify-center rounded-full font-bold text-ink"
          style={{ background: ['#c2ff80', '#ff9db8'][who] }}
          aria-hidden
        >
          {PEOPLE[who][0]}
        </span>
        {PEOPLE[who]}
      </p>
      <div className="relative aspect-square overflow-hidden rounded-xl bg-black/20">
        {SONGS.map((s, i) => (
          <img
            key={s.title}
            src={s.cover}
            alt={i === room.song ? `Album cover, ${s.artist}` : ''}
            width={640}
            height={640}
            loading="lazy"
            className={`absolute inset-0 size-full object-cover transition-opacity duration-700 ${i === room.song ? '' : 'opacity-0'}`}
          />
        ))}
      </div>
      <p className="mt-3 truncate text-lg font-bold tracking-tight sm:mt-4 sm:text-2xl">{song.title}</p>
      <p className="truncate text-sm text-white/75 sm:text-base">{song.artist}</p>
      <div className="mt-4 h-1.5 overflow-hidden rounded-full bg-white/20">
        <div
          key={room.song}
          className="h-full origin-left rounded-full bg-lime transition-transform duration-1000 ease-linear"
          style={{ transform: `scaleX(${room.at / song.secs})` }}
        />
      </div>
      <div className="mt-2 flex items-center justify-center sm:mt-1 sm:max-lg:justify-between xl:justify-between">
        <span className="hidden w-12 text-sm text-white/75 tabular-nums sm:max-lg:block xl:block">{clock(room.at)}</span>
        <div className="flex items-center sm:gap-1">
          <button type="button" className={button} onClick={() => act('previous')} aria-label="Previous song">
            <HugeiconsIcon icon={PreviousIcon} size={24} strokeWidth={2} />
          </button>
          <button
            type="button"
            className="flex size-14 items-center justify-center rounded-full bg-lime text-ink transition-[scale] duration-200 hover:scale-105 active:scale-90"
            onClick={() => act('toggle')}
            aria-label={room.playing ? 'Pause' : 'Play'}
          >
            <HugeiconsIcon icon={room.playing ? PauseIcon : PlayIcon} size={26} strokeWidth={2.2} />
          </button>
          <button type="button" className={button} onClick={() => act('next')} aria-label="Next song">
            <HugeiconsIcon icon={NextIcon} size={24} strokeWidth={2} />
          </button>
        </div>
        <span className="hidden w-12 text-right text-sm text-white/75 tabular-nums sm:max-lg:block xl:block">{clock(song.secs)}</span>
      </div>
    </div>
  )
}

/* Two people in one room. Whoever presses, it happens for both, which is all the feature is. */
export default function Together() {
  const [ref, onScreen] = useOnScreen<HTMLDivElement>()
  const [room, setRoom] = useState<Room>(() => ({ song: 0, at: 84, playing: !still(), said: 'Press something on either side.' }))
  const running = room.playing && onScreen

  useEffect(() => {
    if (!running) return
    const t = setInterval(
      () =>
        setRoom(r =>
          r.at + 1 < SONGS[r.song].secs ? { ...r, at: r.at + 1 } : { ...r, at: 0, song: (r.song + 1) % SONGS.length },
        ),
      1000,
    )
    return () => clearInterval(t)
  }, [running])

  const act = (who: number) => (what: 'toggle' | 'next' | 'previous') =>
    setRoom(r => {
      const me = who === 0
      if (what === 'toggle')
        return {
          ...r,
          playing: !r.playing,
          said: r.playing
            ? me ? 'You pressed pause. It stopped for Mika too.' : 'Mika pressed pause. It stopped for you too.'
            : me ? 'You pressed play. You both hear the same second.' : 'Mika pressed play. You both hear the same second.',
        }
      const song = (r.song + (what === 'next' ? 1 : SONGS.length - 1)) % SONGS.length
      return { ...r, song, at: 0, playing: true, said: `${me ? 'You' : 'Mika'} put on ${SONGS[song].title}, for both of you.` }
    })

  return (
    <section className="field lime overflow-clip py-24 lg:py-36">
      <div className="wrap grid items-center gap-x-16 gap-y-14 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.08fr)]">
        <div>
          <Big lines={['Press play', 'with friends']} className="text-[clamp(3rem,7.4vw,7rem)]" />
          <Rise className="mt-8 max-w-[34rem] text-xl leading-relaxed text-dim">
            <p>
              Start a Listen Together room and send the link. Every play, skip and queue change lands for everyone at
              the same moment, on computers and on phones. Each of you streams your own audio, so it sounds as good as
              it does alone.
            </p>
            <h3 className="mt-10 flex items-center gap-3 text-2xl font-semibold text-text">
              <HugeiconsIcon icon={UserMultipleIcon} size={26} strokeWidth={2} className="shrink-0" />
              Or keep them around
            </h3>
            <p className="mt-2">
              Add friends to see what they have on, send them a song, and listen along with one click. It is optional,
              and you choose who sees what you play.
            </p>
          </Rise>
        </div>
        <div ref={ref}>
          <div className="grid grid-cols-2 gap-3 max-sm:-mx-1 sm:gap-6">
            {PEOPLE.map((p, i) => (
              <Rise key={p} at={i * 120} className={i ? 'mt-8 sm:mt-16' : 'mb-8 sm:mb-16'}>
                <Player who={i} room={room} act={act(i)} />
              </Rise>
            ))}
          </div>
          <p className="mt-6 text-center text-lg font-semibold" aria-live="polite">
            {room.said}
          </p>
        </div>
      </div>
    </section>
  )
}

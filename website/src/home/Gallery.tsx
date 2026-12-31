import { useRef, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowLeft02Icon, ArrowRight02Icon } from '@hugeicons/core-free-icons'
import { Big, Dot } from '@/components/Site'
import artist from '@/assets/screen-artist.webp'
import folders from '@/assets/screen-folders.webp'
import video from '@/assets/screen-video.webp'
import theater from '@/assets/app-theater.webp'
import equalizer from '@/assets/app-equalizer.webp'
import mini from '@/assets/app-mini.webp'

/* `w` and `h` are the picture's own size: they stand in one row at one height. */
const SHOTS = [
  { img: artist, w: 1680, h: 945, alt: 'An artist page with a full-width photo, the top songs and the latest release', title: 'The whole catalog', body: 'Albums, artists, moods and mixes. Results show up as you type, and Ctrl+K searches from any page.' },
  { img: theater, w: 1800, h: 1125, alt: 'Theater mode: the album cover at full height beside the queue', title: 'Theater mode', body: 'The whole screen for one song, with its lyrics or the queue beside it.' },
  { img: equalizer, w: 1100, h: 1181, alt: 'The equalizer with ten sliders over the live sound and a row of presets', title: 'An equalizer that listens back', body: 'Draw a curve over the live sound, start from a preset, or pick your headphones out of 6,000.' },
  { img: folders, w: 1440, h: 810, alt: 'A folder with a banana picture of its own, holding folders, playlists and artists', title: 'Folders, with faces', body: 'Playlists, albums, artists and songs in folders, each with its own picture, in your order.' },
  { img: video, w: 1264, h: 949, alt: 'A music video playing where the album cover usually is', title: 'Watch it, if you like', body: 'Music videos play where the cover sits. One switch goes back to the song.' },
]

export default function Gallery() {
  const row = useRef<HTMLUListElement>(null)
  const [end, setEnd] = useState<'start' | 'end' | null>('start')
  const go = (by: number) => {
    const el = row.current!
    // The card nearest the left edge, and the one beside it.
    const pad = parseFloat(getComputedStyle(el).paddingLeft)
    const lefts = [...el.children].map(c => (c as HTMLElement).offsetLeft - pad)
    const now = lefts.reduce((best, l, i) => (Math.abs(l - el.scrollLeft) < Math.abs(lefts[best] - el.scrollLeft) ? i : best), 0)
    el.scrollTo({ left: lefts[Math.max(0, Math.min(lefts.length - 1, now + by))], behavior: 'smooth' })
  }
  const arrow =
    'flex size-14 items-center justify-center rounded-full border-2 border-line transition-[background-color,opacity] duration-200 hover:bg-white/10 disabled:opacity-30 disabled:hover:bg-transparent'

  return (
    <section className="field ink overflow-clip py-24 lg:py-36">
      <div className="wrap flex flex-wrap items-end justify-between gap-8">
        <Big lines={['Go down', 'the rabbit hole']} />
        <div className="flex gap-3 max-sm:hidden">
          <button type="button" className={arrow} disabled={end === 'start'} onClick={() => go(-1)} aria-label="Previous picture">
            <HugeiconsIcon icon={ArrowLeft02Icon} size={26} strokeWidth={2} />
          </button>
          <button type="button" className={arrow} disabled={end === 'end'} onClick={() => go(1)} aria-label="Next picture">
            <HugeiconsIcon icon={ArrowRight02Icon} size={26} strokeWidth={2} />
          </button>
        </div>
      </div>

      <ul
        ref={row}
        tabIndex={0}
        aria-label="Pictures of the app"
        onScroll={e => {
          const el = e.currentTarget
          setEnd(el.scrollLeft < 8 ? 'start' : el.scrollLeft > el.scrollWidth - el.clientWidth - 8 ? 'end' : null)
        }}
        className="no-bar mt-12 flex snap-x snap-mandatory gap-5 overflow-x-auto px-[max(clamp(1.25rem,4.5vw,4rem),calc((100vw-90rem)/2+4rem))] [scroll-padding-inline:max(clamp(1.25rem,4.5vw,4rem),calc((100vw-90rem)/2+4rem))] sm:gap-8 lg:mt-16"
      >
        {SHOTS.map(s => (
          <li key={s.title} className="flex shrink-0 snap-start flex-col [--h:clamp(15rem,min(48vw,64vh),36rem)]" style={{ width: `min(calc(var(--h) * ${s.w / s.h}), 86vw)` }}>
            <img
              src={s.img}
              alt={s.alt}
              width={s.w}
              height={s.h}
              loading="lazy"
              className="h-(--h) w-full rounded-xl object-cover object-left-top sm:rounded-2xl"
            />
            <h3 className="mt-5 text-2xl font-semibold tracking-tight">{s.title}</h3>
            <p className="mt-1 max-w-md text-lg leading-snug text-dim">{s.body}</p>
          </li>
        ))}
      </ul>

      {/* The mini player at about the size it has on a desktop. */}
      <div className="wrap mt-24 grid items-center gap-x-16 gap-y-8 lg:mt-32 lg:grid-cols-[minmax(0,1.2fr)_minmax(0,1fr)]">
        <img src={mini} alt="The mini player: cover, controls and the next songs in a small card" width={1120} height={360} loading="lazy" className="w-full rounded-[1.1rem] sm:rounded-[1.6rem]" />
        <div>
          <h3 className="display text-4xl sm:text-6xl">
            Or keep it small
            <Dot />
          </h3>
          <p className="mt-4 max-w-md text-lg leading-relaxed text-dim">
            The mini player is a card with the controls and the queue or the lyrics. On Windows and macOS it stays on
            top while you work.
          </p>
        </div>
      </div>
    </section>
  )
}

import { useEffect, useState, type CSSProperties } from 'react'
import { Big, Rise } from '@/components/Site'
import { useSeen } from '@/lib/seen'
import lime from '@/assets/theme-lime.webp'
import standard from '@/assets/theme-default.webp'
import light from '@/assets/theme-light.webp'
import tokyo from '@/assets/theme-tokyonight.webp'
import catppuccin from '@/assets/theme-catppuccin.webp'
import caffeine from '@/assets/theme-caffeine.webp'
import neon from '@/assets/theme-neon.webp'
import breeze from '@/assets/theme-breeze.webp'
import material from '@/assets/theme-material.webp'

/* The real app at the same moment in each look, so only the colors change between two of them.
   `page` and `accent` are the theme's own (native/src/theme.css); the section takes them too. */
const LOOKS = [
  { name: 'Yours', shot: lime, page: '#f1fbdf', ink: '#16060c', accent: '#8ae500', over: '#0c090c' },
  { name: 'Default', shot: standard, page: '#24101a', ink: '#fff', accent: '#a50036', over: '#0c090c' },
  { name: 'Light', shot: light, page: '#ffe3ea', ink: '#16060c', accent: '#c70036', over: '#ffffff' },
  { name: 'Tokyo Night', shot: tokyo, page: '#292e42', ink: '#c0caf5', accent: '#7aa2f7', over: '#1a1b26' },
  { name: 'Catppuccin', shot: catppuccin, page: '#dccdf7', ink: '#33264d', accent: '#8839ef', over: '#eff1f5' },
  { name: 'Caffeine', shot: caffeine, page: '#ffe0c2', ink: '#2a1a0c', accent: '#ffe0c2', over: '#111111' },
  { name: 'Neon', shot: neon, page: '#ff00c8', ink: '#0c0c1d', accent: '#ff00c8', over: '#0c0c1d' },
  { name: 'Breeze', shot: breeze, page: '#c9f3d9', ink: '#0d3320', accent: '#22c55e', over: '#f0f8ff' },
  { name: 'Material You', shot: material, page: '#cfbcff', ink: '#231942', accent: '#cfbcff', over: '#141218' },
]

export default function Colors() {
  const [pick, setPick] = useState(0)
  // The others load when the section comes near, so a press never waits for one.
  const [ref, near] = useSeen<HTMLElement>('0px 0px 60% 0px')
  const [shown, setShown] = useState([0])
  useEffect(() => {
    if (near) LOOKS.forEach(l => void (new Image().src = l.shot))
  }, [near])
  const look = LOOKS[pick]

  return (
    <section
      ref={ref}
      className="field pulp py-24 transition-colors duration-700 ease-out lg:py-36"
      style={{ '--ground': look.page, '--text': look.ink, '--dim': look.ink, '--pop': look.ink, '--on-pop': look.page } as CSSProperties}
    >
      <div className="wrap">
        <div className="grid items-end gap-x-16 gap-y-8 lg:grid-cols-[minmax(0,1fr)_24rem]">
          <Big lines={['Any color', 'you like']} />
          <Rise className="text-xl leading-relaxed">
            Take a theme or mix your own: accent, fonts, how round the corners are. Or let every cover color the app
            while it plays.
          </Rise>
        </div>

        <div className="no-bar mt-10 -mr-[clamp(1.25rem,4.5vw,4rem)] flex gap-2 overflow-x-auto py-1 pr-6 pl-1 -ml-1 lg:mr-0 lg:flex-wrap lg:overflow-visible" role="radiogroup" aria-label="Theme">
          {LOOKS.map((l, i) => (
            <label
              key={l.name}
              className={`relative flex h-12 shrink-0 cursor-pointer items-center gap-2.5 rounded-full pr-5 pl-2 font-semibold transition-colors duration-300 has-focus-visible:outline-3 has-focus-visible:outline-offset-2 ${
                i === pick ? 'bg-text text-ground' : 'bg-text/8 hover:bg-text/16'
              }`}
            >
              <input
                type="radio"
                name="look"
                className="sr-only"
                checked={i === pick}
                onChange={() => {
                  setPick(i)
                  setShown(s => [...s.filter(x => x !== i), i])
                }}
              />
              <span
                aria-hidden
                className="size-8 rounded-full ring-1 ring-black/15"
                style={{ background: `linear-gradient(135deg, ${l.over} 50%, ${l.accent} 50%)` }}
              />
              {l.name}
            </label>
          ))}
        </div>

        <Rise className="mt-8">
          {/* Every look seen so far stays under the newest, which fades in over them. */}
          <div className="relative aspect-[1800/1125] w-[46rem] overflow-hidden rounded-[10px] shadow-[0_40px_90px_-30px_rgb(0_0_0/0.6)] sm:w-full sm:rounded-2xl">
            {shown.map(i => (
              <img
                key={i}
                src={LOOKS[i].shot}
                alt={i === pick ? `Limusic in the look ${LOOKS[i].name}` : ''}
                width={1800}
                height={1125}
                loading="lazy"
                className="absolute inset-0 size-full transition-opacity duration-600 ease-out starting:opacity-0"
              />
            ))}
          </div>
        </Rise>
      </div>
    </section>
  )
}

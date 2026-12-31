import { useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon, PauseIcon, PlayIcon, Search01Icon, Timer02Icon, TranslateIcon } from '@hugeicons/core-free-icons'
import { Big, Rise } from '@/components/Site'
import { still, useOnScreen } from '@/lib/seen'

/* Lines of our own, so nobody's lyrics are quoted here. */
const LINES = [
  { en: 'I left the window open for the city to come in', es: 'Dejé la ventana abierta para que entrara la ciudad', de: 'Ich ließ das Fenster offen, damit die Stadt hereinkommt', ja: '街が入ってこられるように 窓を開けておいた' },
  { en: 'and every quiet corner had a song beneath its skin', es: 'y en cada rincón callado se escondía una canción', de: 'und in jeder stillen Ecke lag ein Lied unter der Haut', ja: '静かな隅のどこにも 歌がひそんでいた' },
  { en: 'Nobody cut the chorus to sell me something new', es: 'Nadie cortó el estribillo para venderme algo nuevo', de: 'Niemand schnitt den Refrain ab, um mir was zu verkaufen', ja: '何かを売るために サビを切る人はいない' },
  { en: 'just a needle and an evening and the long road home to you', es: 'solo una aguja, una noche y el camino largo hacia ti', de: 'nur eine Nadel und ein Abend und der lange Weg zu dir', ja: '針と夜と 君へ帰る遠い道だけ' },
  { en: 'So turn it up', es: 'Así que súbelo', de: 'Also dreh es auf', ja: 'だから 音を上げて' },
  { en: 'let the whole street know', es: 'que se entere toda la calle', de: 'die ganze Straße soll es hören', ja: '通りじゅうに聞かせよう' },
  { en: 'every word is landing', es: 'cada palabra cae', de: 'jedes Wort fällt genau dahin', ja: 'ひとつひとつの言葉が' },
  { en: 'where the words should go', es: 'justo donde tiene que caer', de: 'wo es hingehört', ja: 'あるべき場所に落ちていく' },
]
const TONGUES = [
  { id: 'es', label: 'Español' },
  { id: 'de', label: 'Deutsch' },
  { id: 'ja', label: '日本語' },
] as const
type Tongue = (typeof TONGUES)[number]['id']

/* The app's lyrics view, playing. The line being sung is a row of CSS animations, one a word, and
   the end of its last word starts the next line, so stopping the animations stops the song. */
function Stage({ tongue }: { tongue: Tongue | null }) {
  const [root, onScreen] = useOnScreen<HTMLDivElement>()
  const list = useRef<HTMLOListElement>(null)
  // `take` counts up when a line is picked by hand, so picking the line being sung starts it over.
  const [{ line, take }, sing] = useState({ line: 0, take: 0 })
  const [playing, setPlaying] = useState(() => !still())
  const [y, setY] = useState(0)

  useLayoutEffect(() => {
    const place = () => setY((list.current!.children[line] as HTMLElement).offsetTop)
    place()
    const ro = new ResizeObserver(place)
    ro.observe(list.current!)
    return () => ro.disconnect()
  }, [line, tongue])

  let at = 280
  return (
    <div ref={root} className="relative">
      <div className="relative h-[27rem] overflow-hidden [mask-image:linear-gradient(transparent,#000_16%,#000_72%,transparent)] sm:h-[34rem] lg:h-[40rem]">
        <ol
          ref={list}
          style={{ transform: `translateY(${-y}px)` }}
          className={`relative top-[18%] text-[clamp(2rem,5.1vw,4.9rem)] transition-transform duration-[900ms] ease-out ${
            playing && onScreen ? '' : 'sweep-wait'
          }`}
        >
          {LINES.map((l, i) => (
            <li key={l.en} className="pb-[0.62em]">
              <button
                type="button"
                onClick={() => sing({ line: i, take: take + 1 })}
                aria-current={i === line || undefined}
                className={`display block w-full text-left text-balance transition-[color,opacity] duration-500 ${
                  i === line ? '' : 'text-white/30 hover:text-white/60'
                }`}
              >
                {i === line
                  ? l.en.split(' ').map((w, n, all) => {
                      const d = 150 + w.length * 48
                      const style = { '--t': `${at}ms`, '--d': `${d}ms`, '--sung': '#8ae500' } as CSSProperties
                      at += d + 45
                      return (
                        <span key={`${take}-${n}`}>
                          <span
                            className="sweep-word"
                            style={style}
                            onAnimationEnd={n < all.length - 1 ? undefined : () => sing({ line: (i + 1) % LINES.length, take })}
                          >
                            {w}
                          </span>{' '}
                        </span>
                      )
                    })
                  : l.en}
                <span
                  lang={tongue ?? undefined}
                  aria-hidden={!tongue}
                  className={`grid text-[max(1.05rem,0.4em)] leading-snug font-medium tracking-normal transition-[grid-template-rows,opacity] duration-500 ease-out ${
                    tongue ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0'
                  } ${i === line ? 'text-white' : ''}`}
                >
                  <span className="overflow-hidden">
                    <span className="block pt-2">{tongue ? l[tongue] : l.es}</span>
                  </span>
                </span>
              </button>
            </li>
          ))}
        </ol>
      </div>
      <button
        type="button"
        onClick={() => setPlaying(p => !p)}
        className="mt-2 inline-flex h-12 items-center gap-2.5 rounded-full border-2 border-line pr-5 pl-4 font-semibold transition-colors hover:bg-white/10"
      >
        <HugeiconsIcon icon={playing ? PauseIcon : PlayIcon} size={20} strokeWidth={2.2} />
        {playing ? 'Pause' : 'Play'}
      </button>
    </div>
  )
}

export default function Sing({ under }: { under: boolean }) {
  const [tongue, setTongue] = useState<Tongue | null>(null)

  return (
    <section className={`field ink pb-24 lg:pb-36 ${under ? 'pt-[calc(var(--over)+5rem)] lg:pt-[calc(var(--over)+8rem)]' : 'pt-24 lg:pt-36'}`}>
      <div className="wrap">
        <Big lines={['Sing every word']} />
        <div className="grid gap-x-16 gap-y-12 lg:mt-4 lg:grid-cols-[minmax(0,1fr)_21rem]">
          <Stage tongue={tongue} />
          <div className="space-y-10 text-lg leading-relaxed text-dim lg:pt-[7.2rem]">
            <Rise>
              <h3 className="flex items-center gap-3 text-2xl font-semibold text-white">
                <HugeiconsIcon icon={Timer02Icon} size={26} strokeWidth={2} className="shrink-0 text-lime" />
                It keeps time
              </h3>
              <p className="mt-2">
                Each word lights up as it is sung, where the source has the timing. Click a line to jump to it, here
                and in the app.
              </p>
            </Rise>
            <Rise>
              <h3 className="flex items-center gap-3 text-2xl font-semibold text-white" id="tongue">
                <HugeiconsIcon icon={TranslateIcon} size={26} strokeWidth={2} className="shrink-0 text-lime" />
                It translates
              </h3>
              <div className="mt-3 flex flex-wrap gap-2" role="group" aria-labelledby="tongue">
                {TONGUES.map(t => (
                  <button
                    key={t.id}
                    type="button"
                    lang={t.id}
                    aria-pressed={tongue === t.id}
                    onClick={() => setTongue(tongue === t.id ? null : t.id)}
                    className={`h-11 rounded-full px-5 text-base font-semibold transition-colors ${
                      tongue === t.id ? 'bg-lime text-ink' : 'bg-white/10 text-white hover:bg-white/20'
                    }`}
                  >
                    {t.label}
                  </button>
                ))}
              </div>
            </Rise>
            <Rise>
              <h3 className="flex items-center gap-3 text-2xl font-semibold text-white">
                <HugeiconsIcon icon={Search01Icon} size={26} strokeWidth={2} className="shrink-0 text-lime" />
                It rarely comes up empty
              </h3>
              <p className="mt-2">
                Nine sources are asked in order, and matched by the song’s exact length. The first is Limusic Lyrics,
                synced by the people who listen.
              </p>
              <a
                href="lyrics/"
                className="mt-3 inline-flex items-center gap-1.5 py-1 font-semibold text-lime decoration-2 underline-offset-4 hover:underline"
              >
                See who syncs them
                <HugeiconsIcon icon={ArrowRight01Icon} size={18} strokeWidth={2.4} />
              </a>
            </Rise>
          </div>
        </div>
      </div>
    </section>
  )
}

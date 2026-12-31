// What every page of the site shares: the bar at the top, the foot, and the small pieces of type.
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  AndroidIcon,
  Cancel01Icon,
  ComputerIcon,
  Copy01Icon,
  Download04Icon,
  GithubIcon,
  Home01Icon,
  KoFiIcon,
  LicenseIcon,
  Menu01Icon,
  Mic01Icon,
  PaypalIcon,
  Shield01Icon,
  Tick02Icon,
  TranslateIcon,
} from '@hugeicons/core-free-icons'
import logo from '@/assets/logo.png'
import { ANDROID_REPO_URL, REPO_URL } from '@/lib/github'
import { DISCORD_URL, KOFI_URL, WEBLATE_URL } from '@/lib/links'
import { useSeen } from '@/lib/seen'
import DiscordMark from './DiscordMark'
import Glide from './Glide'

const out = { target: '_blank', rel: 'noreferrer' }

const Icon = ({ of, size = 20 }: { of: typeof Mic01Icon; size?: number }) => (
  <HugeiconsIcon icon={of} size={size} strokeWidth={2} className="shrink-0" />
)

/* The stop in the wordmark, which every headline ends on. With `glide` it only keeps the place, to
   the em, for the one that travels down the page (./Glide.tsx). */
export function Dot({ glide }: { glide?: 'sans' | 'mono' }) {
  useEffect(() => {
    if (glide) dispatchEvent(new Event('dot'))
  }, [glide])
  if (!glide) return <span className="text-pop">.</span>
  return (
    <span className="relative text-transparent">
      .
      <i
        data-dot
        className={`absolute ${
          glide === 'sans'
            ? 'top-[0.861em] left-[0.063em] h-[0.175em] w-[0.169em]'
            : 'top-[0.836em] left-[0.195em] h-[0.201em] w-[0.21em]'
        }`}
      />
    </span>
  )
}

/* A headline, line by line as given; a line that does not fit wraps inside its own. The page's own
   (`h1`) comes up with the page, the others when they are scrolled to. */
export function Big({
  lines,
  as: Tag = 'h2',
  className = 'text-[clamp(3rem,9vw,9rem)]',
  dot = true,
}: {
  lines: string[]
  as?: 'h1' | 'h2'
  className?: string
  dot?: boolean
}) {
  const [ref, seen] = useSeen<HTMLHeadingElement>('0px 0px -8% 0px')
  return (
    <Tag ref={ref} className={`display ${className} ${Tag === 'h1' ? 'seen now' : seen ? 'seen' : ''}`}>
      {lines.map((l, i) => (
        <span key={l} className="big-line" style={{ '--at': `${i * 90}ms` } as CSSProperties}>
          <span>
            {l}
            {dot && i === lines.length - 1 ? <Dot glide={Tag === 'h1' ? 'sans' : undefined} /> : ' '}
          </span>
        </span>
      ))}
    </Tag>
  )
}

export function Rise({ children, className = '', at = 0 }: { children: ReactNode; className?: string; at?: number }) {
  const [ref, seen] = useSeen<HTMLDivElement>()
  return (
    <div ref={ref} className={`rise ${seen ? 'seen' : ''} ${className}`} style={{ '--at': `${at}ms` } as CSSProperties}>
      {children}
    </div>
  )
}

/* `solid` is the one thing to press in its part of the page, `line` whatever stands beside it. */
export function Button({
  href,
  kind = 'solid',
  external,
  className = '',
  children,
}: {
  href: string
  kind?: 'solid' | 'line'
  external?: boolean
  className?: string
  children: ReactNode
}) {
  return (
    <a
      href={href}
      {...(external && out)}
      className={`inline-flex min-h-14 items-center justify-center gap-3 rounded-full px-7 text-lg font-semibold max-sm:gap-2.5 max-sm:px-6 max-sm:text-base transition-[scale,background-color] duration-300 ease-out active:scale-[0.97] ${
        kind === 'solid'
          ? 'bg-pop text-on-pop hover:scale-[1.03]'
          : 'border-2 border-line hover:bg-text/10'
      } ${className}`}
    >
      {children}
    </a>
  )
}

export function Wordmark({ className = 'text-2xl', glide }: { className?: string; glide?: 'mono' }) {
  return (
    <span className={`font-mono font-bold tracking-[-0.05em] ${className}`}>
      Limusic
      <Dot glide={glide} />
    </span>
  )
}

/* `home` is the way back to the landing page from this one. */
export function Nav({ home, stars, download }: { home: string; stars?: number | null; download?: string }) {
  // Clear over the top of the page, near-black once the page has moved under it.
  const menu = useRef<HTMLDialogElement>(null)
  const [moved, setMoved] = useState(() => scrollY > 24)
  useEffect(() => {
    const on = () => setMoved(scrollY > 24)
    addEventListener('scroll', on, { passive: true })
    return () => removeEventListener('scroll', on)
  }, [])

  const links = (
    <>
      <a href={`${home}#android`}>
        <Icon of={AndroidIcon} />
        Android
      </a>
      <a href={`${home}lyrics/`}>
        <Icon of={Mic01Icon} />
        Lyrics board
      </a>
      <a href={DISCORD_URL} {...out}>
        <DiscordMark size={20} />
        Discord
      </a>
      <a href={REPO_URL} {...out}>
        <Icon of={GithubIcon} />
        GitHub
        {stars ? (
          <span className="font-normal opacity-70" title={`${stars.toLocaleString('en')} stars`}>
            ★ {stars.toLocaleString('en')}
          </span>
        ) : null}
      </a>
    </>
  )

  return (
    <header
      className={`fixed inset-x-0 top-0 z-50 text-white transition-colors duration-300 ${moved ? 'ink bg-ink' : 'crimson'}`}
    >
      <nav className="wrap flex h-16 items-center gap-3 lg:gap-6 xl:gap-8" aria-label="Main">
        <a href={home || "#"} className="mr-auto flex items-center gap-2.5">
          <img src={logo} alt="" width={30} height={30} />
          <Wordmark />
        </a>
        <div className="hidden items-center gap-6 font-medium whitespace-nowrap lg:flex xl:gap-8 [&_a]:flex [&_a]:items-center [&_a]:gap-2 [&_a]:decoration-lime [&_a]:decoration-2 [&_a]:underline-offset-8 [&_a:hover]:underline">
          {links}
        </div>
        <a
          href={download ?? `${home}#download`}
          className="inline-flex h-11 items-center rounded-full bg-lime px-5 font-semibold text-ink transition-[scale] duration-300 ease-out hover:scale-[1.04] active:scale-[0.97]"
        >
          Download
        </a>
        <button type="button" onClick={() => menu.current!.showModal()} aria-label="Menu" aria-haspopup="dialog" className="-mr-2 flex size-11 items-center justify-center lg:hidden">
          <HugeiconsIcon icon={Menu01Icon} size={26} strokeWidth={2} />
        </button>
      </nav>
      {/* A press on a link closes it, also when the link only moves this page. */}
      <dialog
        ref={menu}
        aria-label="Menu"
        onClick={e => (e.target as HTMLElement).closest('a') && e.currentTarget.close()}
        className="crimson field fixed inset-0 h-dvh max-h-none w-screen max-w-none flex-col justify-between p-6 pt-2 open:flex"
      >
        <button
          type="button"
          onClick={() => menu.current!.close()}
          aria-label="Close menu"
          className="-mr-2 flex size-12 items-center justify-center self-end"
        >
          <HugeiconsIcon icon={Cancel01Icon} size={28} strokeWidth={2} />
        </button>
        <div className="display flex flex-col gap-6 text-5xl [&_a]:flex [&_a]:items-center [&_a]:gap-4 [&_span]:text-2xl [&_svg]:size-9">
          <a href={home || '#'}>
            <Icon of={Home01Icon} />
            Home
          </a>
          {links}
          <a href={`${home}#download`} className="text-lime">
            <Icon of={Download04Icon} />
            Download
          </a>
        </div>
      </dialog>
    </header>
  )
}

export function Footer({ home }: { home: string }) {
  // Without an icon of the set it is Discord, which has the app's own mark.
  const groups: { title: string; links: [string, string, typeof Mic01Icon | null][] }[] = [
    {
      title: 'Limusic',
      links: [
        ['Download', `${home}#download`, Download04Icon],
        ['Android', `${home}#android`, AndroidIcon],
        ['Lyrics board', `${home}lyrics/`, Mic01Icon],
        ['Privacy', `${home}privacy/`, Shield01Icon],
      ],
    },
    {
      title: 'Take part',
      links: [
        ['Discord', DISCORD_URL, null],
        ['Translate it', WEBLATE_URL, TranslateIcon],
      ],
    },
    {
      title: 'Source',
      links: [
        ['Desktop', REPO_URL, ComputerIcon],
        ['Android', ANDROID_REPO_URL, AndroidIcon],
        ['GPL-3.0 license', `${REPO_URL}/blob/master/LICENSE`, LicenseIcon],
      ],
    },
  ]
  return (
    <>
      <footer className="field ink overflow-clip">
        <div className="wrap grid grid-cols-2 gap-x-8 gap-y-12 py-16 sm:grid-cols-3 lg:grid-cols-[1.6fr_1fr_1fr_1fr] lg:py-20">
          <div className="col-span-2 sm:col-span-3 lg:col-span-1">
            <a
              href={KOFI_URL}
              {...out}
              className="inline-flex h-14 items-center gap-2.5 rounded-full border-2 border-line px-6 text-lg font-semibold transition-colors hover:bg-text/10"
            >
              <Icon of={KoFiIcon} size={26} />
              <Icon of={PaypalIcon} size={24} />
              Donations are welcome
            </a>
            <p className="mt-6 max-w-sm text-sm leading-relaxed text-dim">
              Limusic is an unofficial, open-source client and is not affiliated with or endorsed by YouTube or
              Google. YouTube Music is a trademark of Google LLC.
            </p>
          </div>
          {groups.map(g => (
            <div key={g.title}>
              <h2 className="text-sm text-dim">{g.title}</h2>
              <ul className="mt-3 space-y-1 text-lg font-medium">
                {g.links.map(([label, href, icon]) => (
                  <li key={label}>
                    <a
                      href={href}
                      {...(href.startsWith('http') && out)}
                      className="inline-flex items-center gap-2.5 py-1 whitespace-nowrap decoration-pop decoration-2 underline-offset-4 hover:underline [&>svg]:text-dim"
                    >
                      {icon ? <Icon of={icon} /> : <DiscordMark size={20} />}
                      {label}
                    </a>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </div>
        {/* The wordmark as wide as the window, cut off by its foot. */}
        <div aria-hidden className="-mb-[0.24em] pl-[0.12em] text-[22.5vw] leading-none whitespace-nowrap text-crimson select-none">
          <Wordmark className="text-[1em]" glide="mono" />
        </div>
      </footer>
      <Glide />
    </>
  )
}

/* Copies `text`, and says so on the button for a moment. */
export function Copy({ text, label }: { text: string; label: string }) {
  const [said, setSaid] = useState<string | null>(null)
  const say = (word: string) => {
    setSaid(word)
    setTimeout(() => setSaid(null), 1600)
  }
  return (
    <button
      type="button"
      onClick={() => navigator.clipboard.writeText(text).then(() => say('Copied'), () => say('Copy it by hand'))}
      className="inline-flex h-11 shrink-0 items-center gap-2 rounded-full bg-pop px-5 font-semibold text-on-pop transition-[scale] duration-200 active:scale-95"
    >
      <HugeiconsIcon icon={said === 'Copied' ? Tick02Icon : Copy01Icon} size={18} strokeWidth={2.2} />
      <span aria-live="polite">{said ?? label}</span>
    </button>
  )
}

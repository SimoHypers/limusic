// What every page of the site shares: the bar at the top, the foot, and the small pieces of type.
import { useEffect, useState, type CSSProperties, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Copy01Icon, Menu01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import logo from '@/assets/logo.png'
import { ANDROID_REPO_URL, REPO_URL } from '@/lib/github'
import { DISCORD_URL, KOFI_URL, WEBLATE_URL } from '@/lib/links'
import { useSeen } from '@/lib/seen'

const out = { target: '_blank', rel: 'noreferrer' }

/* The stop in the wordmark, which every headline ends on. */
export const Dot = () => <span className="text-pop">.</span>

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
            {dot && i === lines.length - 1 ? <Dot /> : ' '}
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

export function Wordmark({ className = 'text-2xl' }: { className?: string }) {
  return (
    <span className={`font-mono font-bold tracking-[-0.05em] ${className}`}>
      Limusic
      <Dot />
    </span>
  )
}

/* `home` is the way back to the landing page from this one. */
export function Nav({ home, stars, download }: { home: string; stars?: number | null; download?: string }) {
  // Clear over the top of the page, near-black once the page has moved under it.
  const [moved, setMoved] = useState(() => scrollY > 24)
  useEffect(() => {
    const on = () => setMoved(scrollY > 24)
    addEventListener('scroll', on, { passive: true })
    return () => removeEventListener('scroll', on)
  }, [])

  const links = (
    <>
      <a href={`${home}#android`}>Android</a>
      <a href={`${home}lyrics/`}>Lyrics board</a>
      <a href={DISCORD_URL} {...out}>
        Discord
      </a>
      <a href={REPO_URL} {...out}>
        GitHub
        {stars ? (
          <span className="ml-2 font-normal opacity-70" title={`${stars.toLocaleString('en')} stars`}>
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
      <nav className="wrap flex h-16 items-center gap-3 lg:gap-8" aria-label="Main">
        <a href={home || "#"} className="mr-auto flex items-center gap-2.5">
          <img src={logo} alt="" width={30} height={30} />
          <Wordmark />
        </a>
        <div className="hidden items-center gap-8 font-medium lg:flex [&_a]:decoration-lime [&_a]:decoration-2 [&_a]:underline-offset-8 [&_a:hover]:underline">
          {links}
        </div>
        <a
          href={download ?? `${home}#download`}
          className="inline-flex h-11 items-center rounded-full bg-lime px-5 font-semibold text-ink transition-[scale] duration-300 ease-out hover:scale-[1.04] active:scale-[0.97]"
        >
          Download
        </a>
        <button type="button" popoverTarget="menu" aria-label="Menu" className="-mr-2 flex size-11 items-center justify-center lg:hidden">
          <HugeiconsIcon icon={Menu01Icon} size={26} strokeWidth={2} />
        </button>
      </nav>
      {/* A press on a link closes it, also when the link only moves this page. */}
      <div
        id="menu"
        popover="auto"
        onClick={e => (e.target as HTMLElement).closest('a') && e.currentTarget.hidePopover()}
        className="crimson field fixed inset-0 h-dvh w-screen max-w-none flex-col justify-between p-6 pt-2 open:flex"
      >
        <button
          type="button"
          popoverTarget="menu"
          popoverTargetAction="hide"
          aria-label="Close menu"
          className="-mr-2 flex size-12 items-center justify-center self-end"
        >
          <HugeiconsIcon icon={Cancel01Icon} size={28} strokeWidth={2} />
        </button>
        <div className="display flex flex-col gap-6 text-5xl [&_span]:text-2xl">
          <a href={home || '#'}>Limusic</a>
          {links}
          <a href={`${home}#download`} className="text-lime">
            Download
          </a>
        </div>
      </div>
    </header>
  )
}

export function Footer({ home }: { home: string }) {
  const groups: { title: string; links: [string, string][] }[] = [
    {
      title: 'Limusic',
      links: [
        ['Download', `${home}#download`],
        ['Android', `${home}#android`],
        ['Lyrics board', `${home}lyrics/`],
        ['Privacy', `${home}privacy/`],
      ],
    },
    {
      title: 'Take part',
      links: [
        ['Discord', DISCORD_URL],
        ['Translate it', WEBLATE_URL],
        ['Buy me a coffee', KOFI_URL],
      ],
    },
    {
      title: 'Source',
      links: [
        ['Desktop', REPO_URL],
        ['Android', ANDROID_REPO_URL],
        ['GPL-3.0 license', `${REPO_URL}/blob/master/LICENSE`],
      ],
    },
  ]
  return (
    <footer className="field ink overflow-clip">
      <div className="wrap grid grid-cols-2 gap-x-8 gap-y-12 py-16 sm:grid-cols-3 lg:grid-cols-[1.6fr_1fr_1fr_1fr] lg:py-20">
        <p className="max-w-sm text-sm leading-relaxed text-dim col-span-2 sm:col-span-3 lg:col-span-1">
          Limusic is an unofficial, open-source client and is not affiliated with or endorsed by YouTube or
          Google. YouTube Music is a trademark of Google LLC.
        </p>
        {groups.map(g => (
          <div key={g.title}>
            <h2 className="text-sm text-dim">{g.title}</h2>
            <ul className="mt-3 space-y-1 text-lg font-medium">
              {g.links.map(([label, href]) => (
                <li key={label}>
                  <a
                    href={href}
                    {...(href.startsWith('http') && out)}
                    className="inline-block py-1 decoration-pop decoration-2 underline-offset-4 hover:underline"
                  >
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
        <Wordmark className="text-[1em]" />
      </div>
    </footer>
  )
}

/* Copies `text`, and says so on the button for a moment. */
export function Copy({ text, label }: { text: string; label: string }) {
  const [done, setDone] = useState(false)
  return (
    <button
      type="button"
      onClick={() =>
        navigator.clipboard.writeText(text).then(() => {
          setDone(true)
          setTimeout(() => setDone(false), 1600)
        })
      }
      className="inline-flex h-11 shrink-0 items-center gap-2 rounded-full bg-pop px-5 font-semibold text-on-pop transition-[scale] duration-200 active:scale-95"
    >
      <HugeiconsIcon icon={done ? Tick02Icon : Copy01Icon} size={18} strokeWidth={2.2} />
      <span aria-live="polite">{done ? 'Copied' : label}</span>
    </button>
  )
}

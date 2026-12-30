// A friend link, https://limusic.app/friend/#<code>, the way room links work (../listen/Listen.tsx):
// the page hands the code on to limusic://friend/<code>, and shows it for whoever that did not open.
// It asks the friends server who the link is from, so the visitor sees a name before they click.
import { useEffect, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowUpRight01Icon, Copy01Icon, Tick02Icon, UserMultipleIcon } from '@hugeicons/core-free-icons'
import logo from '@/assets/logo.png'

const SERVER = 'https://friends.limusic.app'
// The app's eight colours (`TINTS` in native/src/ui/friends.rs).
const TINTS = [
  'hsl(348 86% 76%)',
  'hsl(24 84% 76%)',
  'hsl(44 62% 62%)',
  'hsl(130 42% 62%)',
  'hsl(182 62% 62%)',
  'hsl(209 90% 76%)',
  'hsl(258 86% 76%)',
  'hsl(318 62% 62%)',
]

type Owner = { name: string; face: { tint?: number; cover?: string }; picture?: string }

const readCode = () => location.hash.slice(1).replace(/[^0-9a-z]/gi, '').toUpperCase().slice(0, 10)

export default function Friend() {
  const [code, setCode] = useState(readCode)
  const [owner, setOwner] = useState<Owner | null>(null)
  const [gone, setGone] = useState(false)
  const [copied, setCopied] = useState(false)

  useEffect(() => {
    const onHash = () => setCode(readCode())
    addEventListener('hashchange', onHash)
    return () => removeEventListener('hashchange', onHash)
  }, [])

  // The server away: the page works without the name. Only its own "gone" means the link is dead.
  useEffect(() => {
    setOwner(null)
    setGone(false)
    if (!code) return
    const stop = new AbortController()
    fetch(`${SERVER}/v1/links/${code}`, { signal: stop.signal })
      .then(async (r) => {
        const body = await r.json()
        if (r.ok) setOwner(body)
        else setGone(body.error === 'gone')
      })
      .catch(() => {})
    return () => stop.abort()
  }, [code])

  const copy = () =>
    navigator.clipboard.writeText(code).then(() => {
      setCopied(true)
      setTimeout(() => setCopied(false), 1600)
    })

  const picture = owner?.picture ? `data:image/jpeg;base64,${owner.picture}` : owner?.face.cover

  return (
    <div className="flex min-h-dvh flex-col">
      <header className="border-b border-border">
        <nav className="mx-auto flex h-14 max-w-5xl items-center gap-3 px-4 sm:px-6">
          <a href="../" className="flex items-center gap-2.5 font-semibold tracking-wide">
            <img src={logo} alt="" className="size-6" />
            Limusic
          </a>
          <a
            href="../#download"
            className="ml-auto inline-flex items-center gap-1.5 rounded-full border border-border px-3.5 py-1.5 text-sm text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
          >
            Get Limusic
            <HugeiconsIcon icon={ArrowUpRight01Icon} size={15} strokeWidth={2} />
          </a>
        </nav>
      </header>

      <main className="flex flex-1 items-center justify-center px-4 py-16">
        <div className="flex w-full max-w-sm flex-col items-center text-center">
          {picture ? (
            <img src={picture} alt="" className="size-28 rounded-full object-cover" />
          ) : owner ? (
            <span
              className="flex size-28 items-center justify-center rounded-full text-5xl font-bold text-black/85"
              style={{ background: TINTS[(owner.face.tint ?? 0) % TINTS.length] }}
            >
              {[...owner.name][0]?.toUpperCase()}
            </span>
          ) : (
            <span className="flex size-28 items-center justify-center rounded-full bg-primary text-primary-foreground">
              <HugeiconsIcon icon={UserMultipleIcon} size={46} strokeWidth={1.6} />
            </span>
          )}
          {code && !gone ? (
            <>
              <h1 className="mt-7 max-w-full text-3xl font-semibold text-balance break-words">
                {owner ? `${owner.name} wants to share music with you` : 'A friend wants to share music with you'}
              </h1>
              <p className="mt-3 text-muted-foreground">
                See what each other plays, send songs and listen together in Limusic, a free YouTube Music player.
              </p>
              <a
                href={`limusic://friend/${code}`}
                className="mt-8 w-full rounded-full bg-primary px-4 py-3 font-medium text-primary-foreground transition-opacity hover:opacity-90"
              >
                Open in Limusic
              </a>
              <a
                href="../#download"
                className="mt-3 w-full rounded-full border border-border px-4 py-3 font-medium transition-colors hover:bg-muted"
              >
                Get Limusic
              </a>
              <p className="mt-8 text-sm text-muted-foreground">
                Didn't open? In Limusic, open Friends at the top, choose Add friend and type this code:
              </p>
              <div className="mt-2 flex items-center gap-3">
                <code className="font-mono text-xl font-semibold tracking-widest select-all">
                  {code.slice(0, 5)} {code.slice(5)}
                </code>
                <button
                  type="button"
                  onClick={copy}
                  aria-label="Copy code"
                  className="shrink-0 cursor-pointer text-muted-foreground transition-colors hover:text-foreground"
                >
                  <HugeiconsIcon icon={copied ? Tick02Icon : Copy01Icon} size={16} strokeWidth={2} />
                </button>
              </div>
              <p className="mt-8 text-xs text-muted-foreground">
                Needs the newest Limusic, on a computer or an Android phone.{' '}
                <a href="../privacy/" className="underline underline-offset-4 hover:text-foreground">
                  Privacy
                </a>
              </p>
            </>
          ) : (
            <>
              <h1 className="mt-7 text-2xl font-semibold">This link doesn't work any more</h1>
              <p className="mt-2 text-muted-foreground">
                Friend links last a week. Ask whoever sent it for a new one.
              </p>
            </>
          )}
        </div>
      </main>
    </div>
  )
}

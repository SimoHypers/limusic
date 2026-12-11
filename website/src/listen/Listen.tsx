// A Listen Together room link, https://limusic.app/listen/#<invite>. Chat apps only make https
// clickable, so the app copies this, and the page hands the invite on to limusic://listen/<invite>,
// which the installers register. The invite stays in the fragment, so it never reaches a server.
// Without the app installed, or on an AppImage that registers nothing, the code is right here.
import { useEffect, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowUpRight01Icon, Copy01Icon, Tick02Icon, UserGroupIcon } from '@hugeicons/core-free-icons'
import logo from '@/assets/logo.png'

function readInvite(): string {
  try {
    return decodeURIComponent(location.hash.slice(1)).trim()
  } catch {
    return ''
  }
}

export default function Listen() {
  const [invite, setInvite] = useState(readInvite)
  const [copied, setCopied] = useState(false)
  // A second room link opened in this tab only changes the fragment, which keeps the page.
  useEffect(() => {
    const onHash = () => setInvite(readInvite())
    addEventListener('hashchange', onHash)
    return () => removeEventListener('hashchange', onHash)
  }, [])

  const copy = () =>
    navigator.clipboard.writeText(invite).then(() => {
      setCopied(true)
      setTimeout(() => setCopied(false), 1600)
    })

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
          <span className="flex size-14 items-center justify-center rounded-full bg-primary text-primary-foreground">
            <HugeiconsIcon icon={UserGroupIcon} size={26} strokeWidth={1.8} />
          </span>
          {invite ? (
            <>
              <h1 className="mt-6 text-2xl font-semibold">You're invited to listen together</h1>
              <p className="mt-2 text-muted-foreground">
                Play the same music, at the same moment, with whoever sent you this.
              </p>
              <a
                href={'limusic://listen/' + encodeURIComponent(invite)}
                className="mt-8 w-full rounded-lg bg-primary px-4 py-2.5 font-medium text-primary-foreground transition-opacity hover:opacity-90"
              >
                Open in Limusic
              </a>
              <p className="mt-8 text-sm text-muted-foreground">
                Didn't open? In Limusic, open Listen Together, choose Join and enter this code:
              </p>
              {/* Selectable text, in full, so a refused clipboard or a long self-hosted invite still
                  leaves the user something to copy by hand. */}
              <div className="mt-3 flex max-w-full items-center gap-3 rounded-lg border border-border px-4 py-2">
                <code className="font-mono text-lg tracking-wider break-all select-all">{invite}</code>
                <button
                  type="button"
                  onClick={copy}
                  aria-label="Copy code"
                  className="shrink-0 cursor-pointer text-muted-foreground transition-colors hover:text-foreground"
                >
                  <HugeiconsIcon icon={copied ? Tick02Icon : Copy01Icon} size={16} strokeWidth={2} />
                </button>
              </div>
              <p className="mt-8 text-sm text-muted-foreground">
                Don't have Limusic?{' '}
                <a href="../#download" className="text-foreground underline underline-offset-4">
                  Get it free
                </a>{' '}
                for Linux, Windows or macOS.
              </p>
            </>
          ) : (
            <>
              <h1 className="mt-6 text-2xl font-semibold">This link has no room in it</h1>
              <p className="mt-2 text-muted-foreground">
                Ask whoever sent it to copy the room link from Listen Together again.
              </p>
            </>
          )}
        </div>
      </main>
    </div>
  )
}

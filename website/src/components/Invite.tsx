// The page behind a link out of the app: a room (../listen) or a friend (../friend). It hands the
// code on to `limusic://`, and shows it for whoever that did not open.
import type { ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowUpRight01Icon, Download04Icon } from '@hugeicons/core-free-icons'
import { Big, Button, Copy, Footer, Nav } from './Site'
import Slice from './Slice'

export default function Invite({
  lines,
  body,
  label,
  link,
  code,
  how,
  children,
}: {
  lines: string[]
  body: string
  /* Lies on the middle of the slice, like the label of a record. */
  label?: ReactNode
  /* None when the page's own link is no good. */
  link?: string
  /* The code as shown, and as copied. */
  code?: { shown: string; copied: string }
  how?: string
  children?: ReactNode
}) {
  return (
    <>
      <Nav home="../" />
      <main className="field crimson relative flex min-h-dvh items-center overflow-clip pt-[calc(66vw+6rem)] pb-16 sm:pt-24">
        <div className="roll-in absolute top-20 right-[-14vw] size-[66vw] sm:inset-y-0 sm:right-[-13vw] sm:my-auto sm:size-[min(54vw,100dvh_-_10rem)]">
          <Slice className="w-full" />
          {label && <div className="absolute inset-[30%] overflow-hidden rounded-full border-8 border-crimson">{label}</div>}
        </div>
        <div className="wrap relative">
          <Big as="h1" key={lines.join()} lines={lines} className="text-[clamp(2.5rem,6.6vw,8rem)] [overflow-wrap:anywhere] sm:max-w-[62%]" />
          <p className="mt-6 max-w-[30rem] text-xl leading-snug text-dim">{body}</p>
          {link && (
            <div className="mt-8 flex flex-wrap gap-3">
              <Button href={link}>
                Open in Limusic
                <HugeiconsIcon icon={ArrowUpRight01Icon} size={22} strokeWidth={2.2} />
              </Button>
              <Button href="../#download" kind="line">
                <HugeiconsIcon icon={Download04Icon} size={22} strokeWidth={2.2} />
                Get Limusic
              </Button>
            </div>
          )}
          {code && (
            <div className="field ink mt-12 max-w-[30rem] rounded-2xl p-5 sm:p-6">
              <p className="text-dim">{how}</p>
              {/* Selectable text, in full, so a refused clipboard or a long self-hosted invite still
                  leaves the user something to copy by hand. */}
              <div className="mt-4 flex items-center justify-between gap-4">
                <code className="min-w-0 font-mono text-2xl font-bold tracking-wide break-all select-all">{code.shown}</code>
                <Copy text={code.copied} label="Copy" />
              </div>
            </div>
          )}
          {children && <p className="mt-5 max-w-[30rem] text-dim">{children}</p>}
        </div>
      </main>
      <Footer home="../" />
    </>
  )
}

// A friend link, https://limusic.app/friend/#<code>, the way room links work (../listen/Listen.tsx):
// the page hands the code on to limusic://friend/<code>, and shows it for whoever that did not open.
// It asks the friends server who the link is from, so the visitor sees a name before they click.
import { useEffect, useState } from 'react'
import Invite from '@/components/Invite'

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

  if (!code || gone)
    return (
      <Invite
        lines={['This link doesn’t', 'work any more']}
        body="Friend links last a week. Ask whoever sent it for a new one."
      />
    )

  const picture = owner?.picture ? `data:image/jpeg;base64,${owner.picture}` : owner?.face.cover
  return (
    <Invite
      lines={[owner?.name ?? 'A friend', 'wants to share', 'music with you']}
      body="See what each other plays, send songs and listen together in Limusic, a free YouTube Music player."
      label={
        picture ? (
          <img src={picture} alt="" className="size-full object-cover" />
        ) : owner ? (
          <span
            className="flex size-full items-center justify-center text-[10vw] font-bold text-black/85 sm:text-[8vw]"
            style={{ background: TINTS[(owner.face.tint ?? 0) % TINTS.length] }}
          >
            {[...owner.name][0]?.toUpperCase()}
          </span>
        ) : undefined
      }
      link={`limusic://friend/${code}`}
      how="Didn’t open? In Limusic, open Friends at the top, choose Add friend and type this code:"
      code={{ shown: `${code.slice(0, 5)} ${code.slice(5)}`, copied: code }}
    >
      Needs the newest Limusic, on a computer or an Android phone.{' '}
      <a href="../privacy/" className="underline underline-offset-4">
        Privacy
      </a>
    </Invite>
  )
}

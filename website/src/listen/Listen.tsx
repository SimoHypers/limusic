// A Listen Together room link, https://limusic.app/listen/#<invite>. Chat apps only make https
// clickable, so the app copies this, and the page hands the invite on to limusic://listen/<invite>,
// which the installers register. The invite stays in the fragment, so it never reaches a server.
// Without the app installed, or on an AppImage that registers nothing, the code is right here.
import { useEffect, useState } from 'react'
import Invite from '@/components/Invite'

function readInvite(): string {
  try {
    return decodeURIComponent(location.hash.slice(1)).trim()
  } catch {
    return ''
  }
}

export default function Listen() {
  const [invite, setInvite] = useState(readInvite)
  // A second room link opened in this tab only changes the fragment, which keeps the page.
  useEffect(() => {
    const onHash = () => setInvite(readInvite())
    addEventListener('hashchange', onHash)
    return () => removeEventListener('hashchange', onHash)
  }, [])

  if (!invite)
    return (
      <Invite
        lines={['This link has', 'no room in it']}
        body="Ask whoever sent it to copy the room link from Listen Together again."
      />
    )
  return (
    <Invite
      lines={['You’re invited', 'to listen together']}
      body="Play the same music, at the same moment, with whoever sent you this."
      link={'limusic://listen/' + encodeURIComponent(invite)}
      how="Didn’t open? In Limusic, open Listen Together, choose Join and enter this code:"
      code={{ shown: invite, copied: invite }}
    >
      Limusic is free, for Linux, Windows and macOS.
    </Invite>
  )
}

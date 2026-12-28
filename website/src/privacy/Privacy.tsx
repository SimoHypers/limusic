// What the servers behind Limusic keep. The Friends part has to match crates/friends-server
// (store.rs and its cleanup): change both together.
import type { ReactNode } from 'react'
import logo from '@/assets/logo.png'
import { REPO_URL } from '@/lib/github'

function Part({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-10">
      <h2 className="text-xl font-semibold">{title}</h2>
      <div className="mt-3 space-y-3 text-muted-foreground">{children}</div>
    </section>
  )
}

const FRIENDS: [string, string][] = [
  ['What you picked: a nickname, a picture or color, a status and a line of text, and whether friends see what you play. A random number holds it together', 'Until you delete your profile, or a year without opening Limusic'],
  ['Who your friends are, and who you blocked', 'Until one of you removes the other, or you unblock them'],
  ['The devices you are signed in on, and the day each was last used', 'A year after the last use'],
  ['A scrambled copy of your recovery code, which cannot be turned back into it', 'Until you make a new one'],
  ['Songs you send', 'Until your friend is done with them, two weeks at most'],
  ['Your friend link', 'A week'],
  ['Reports about a person', '90 days'],
  ['The song you play and the last one you played', 'Never written down. Passed on to your friends, and gone from memory after a day'],
  ['Internet addresses', 'Never written down. Kept scrambled in memory for an hour, against abuse'],
]

export default function Privacy() {
  return (
    <div className="min-h-dvh">
      <header className="border-b border-border">
        <nav className="mx-auto flex h-14 max-w-3xl items-center px-4 sm:px-6">
          <a href="../" className="flex items-center gap-2.5 font-semibold tracking-wide">
            <img src={logo} alt="" className="size-6" />
            Limusic
          </a>
        </nav>
      </header>
      <main className="mx-auto max-w-3xl px-4 py-14 sm:px-6">
        <h1 className="text-3xl font-semibold">Privacy</h1>
        <p className="mt-3 text-muted-foreground">
          Limusic plays music without a server of its own. Your Google sign-in stays on your computer and goes to
          Google only. Three features use a server we run, and only when you use them.
        </p>

        <Part title="Friends">
          <p>
            Friends is optional. You pick a nickname and a picture, and your friends see those and the song you have
            on. It has nothing to do with your Google account: the server never sees that, your email or your YouTube
            name. It is for people who are 16 or older.
          </p>
          <table className="w-full text-left text-sm">
            <thead>
              <tr className="border-b border-border text-foreground">
                <th className="py-2 pr-6 font-medium">What is stored</th>
                <th className="py-2 font-medium">For how long</th>
              </tr>
            </thead>
            <tbody>
              {FRIENDS.map(([what, long]) => (
                <tr key={what} className="border-b border-border align-top">
                  <td className="py-2.5 pr-6">{what}</td>
                  <td className="py-2.5">{long}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <p>
            You can delete your profile whenever you like, in Settings under Friends, and all of it goes at once. The
            daily backups never have the songs you sent or a picture you uploaded, and each is deleted after a week.
          </p>
        </Part>

        <Part title="Listen Together">
          <p>
            A room exists only while people are in it: the name you picked, the room's code and its queue. Nothing is
            written down.
          </p>
        </Part>

        <Part title="Limusic Lyrics">
          <p>
            Lyrics you contribute are public. They are sent without a name unless you link an account to be credited.
          </p>
        </Part>

        <Part title="Who else is involved">
          <p>
            Our servers are rented from OVH, and the traffic to them passes through Cloudflare, which keeps attacks
            away. We sell nothing and show no ads.
          </p>
        </Part>

        <Part title="Questions">
          <p>
            Everything above can be checked in{' '}
            <a href={REPO_URL} className="text-foreground underline underline-offset-4">
              the source code
            </a>
            , and questions are welcome there.
          </p>
        </Part>
      </main>
    </div>
  )
}

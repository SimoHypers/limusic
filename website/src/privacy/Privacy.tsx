// What the servers behind Limusic keep. The Friends part has to match crates/friends-server
// (store.rs, its cleanup and deploy/), which a test there checks column by column: change both together.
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
  ['What you picked: a nickname, a picture or color, a status and a line of text, and whether friends see what you play. A random number holds it together, with the day you last opened Limusic', 'Until you delete your profile, or a year without opening Limusic'],
  ['Who your friends are, which of them see what you play, and who you blocked', 'Until one of you removes the other, or you unblock them'],
  ['The devices you are signed in on: Windows, Mac, Linux or phone, a scrambled key, and the day each was last used', 'Until you sign out there, or a year after the last use'],
  ['A scrambled copy of your recovery code, which cannot be turned back into it', 'Until you make a new one'],
  ['Songs you send, and the word that you opened a friend’s link', 'Until your friend is done with them, two weeks at most'],
  ['Your friend link', 'A week at most'],
  ['Reports about a person: who sent it, and the nickname it was about', '90 days'],
  ['The song you play and the last one you played', 'Never written down. Passed on to your friends, and gone from memory after a day'],
  ['Internet addresses', 'Never written down. Kept scrambled in memory for a day at most, against abuse'],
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
          Google only. Three features use a server we run. Friends and Listen Together do so once you use them. Lyrics
          are looked up there unless you turn that off.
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
            You can delete your profile whenever you like, in Settings under Friends, and all of it goes at once. There
            is a backup every hour, in case the server breaks. It never has the songs you sent or a picture you
            uploaded, and it is deleted after a week.
          </p>
        </Part>

        <Part title="Listen Together">
          <p>
            A room exists only while people are in it: the name and picture you picked, the room's code and its queue.
            Nothing is written down. Linking your own devices uses the same server, in the same way.
          </p>
        </Part>

        <Part title="Limusic Lyrics">
          <p>
            For the lyrics of a song Limusic asks our server first. It sends the song's YouTube id, title, artist and
            length, and nothing else. If the lyrics came from somewhere else, or were made by our
            community, it also says which song that was. The server keeps that for a month at most, next to a scrambled
            form of your internet address, so that nobody counts twice. You can take Limusic off the list of lyrics
            sources in Settings, and then it is not asked.
          </p>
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
            What the app, Friends and Listen Together do can be checked in{' '}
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

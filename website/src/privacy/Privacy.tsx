// What the servers behind Limusic keep. The Friends part has to match crates/friends-server
// (store.rs, its cleanup and deploy/), which a test there checks column by column: change both together.
import type { ReactNode } from 'react'
import { Big, Dot, Footer, Nav } from '@/components/Site'
import { REPO_URL } from '@/lib/github'

function Part({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="grid gap-x-16 gap-y-5 border-t-2 border-text py-12 lg:grid-cols-[minmax(0,5fr)_minmax(0,8fr)] lg:py-16">
      <h2 className="display text-[clamp(2.25rem,4vw,3.75rem)]">
        {title}
        <Dot />
      </h2>
      <div className="max-w-[44rem] space-y-5 text-lg leading-relaxed">{children}</div>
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
    <>
      <Nav home="../" />
      <header className="field crimson pt-32 pb-14 lg:pt-44 lg:pb-20">
        <div className="wrap grid items-end gap-x-16 gap-y-8 lg:grid-cols-[minmax(0,5fr)_minmax(0,8fr)]">
          <Big as="h1" lines={['Privacy']} className="text-[clamp(4rem,9vw,9.5rem)]" />
          <p className="max-w-[44rem] text-xl leading-relaxed text-dim">
            Limusic plays music without a server of its own. Your Google sign-in stays on your computer and goes to
            Google only. Three features use a server we run. Friends and Listen Together do so once you use them. Lyrics
            are looked up there unless you turn that off.
          </p>
        </div>
      </header>
      <main className="field pulp">
        <div className="wrap py-12 lg:py-20 [&>section:first-child]:border-t-0">
          <Part title="Friends">
            <p>
              Friends is optional. You pick a nickname and a picture, and your friends see those and the song you have
              on. It has nothing to do with your Google account: the server never sees that, your email or your YouTube
              name. It is for people who are 16 or older.
            </p>
            <table className="w-full text-left text-base">
              <thead>
                <tr className="border-b-2 border-text">
                  <th className="py-3 pr-6 font-semibold">What is stored</th>
                  <th className="w-[36%] py-3 font-semibold">For how long</th>
                </tr>
              </thead>
              <tbody>
                {FRIENDS.map(([what, long]) => (
                  <tr key={what} className="border-b border-line align-top">
                    <td className="py-3.5 pr-6">{what}</td>
                    <td className="py-3.5 text-dim">{long}</td>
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
              <a href={REPO_URL} className="font-semibold text-pop underline underline-offset-4">
                the source code
              </a>
              , and questions are welcome there.
            </p>
          </Part>
        </div>
      </main>
      <Footer home="../" />
    </>
  )
}

import { HugeiconsIcon } from '@hugeicons/react'
import { ComputerIcon, LibraryIcon, Link04Icon, VolumeHighIcon } from '@hugeicons/core-free-icons'
import { Big, Rise } from '@/components/Site'
import { WEBLATE_URL } from '@/lib/links'

const NOTES: { icon: typeof LibraryIcon; title: string; lines: string[] }[] = [
  {
    icon: VolumeHighIcon,
    title: 'Sound',
    lines: [
      'No ad breaks: the audio stream plays directly',
      'Gapless, with every song at the same loudness',
      'Tempo, pitch and reverb',
      'Karaoke that takes the vocals out, on your computer',
      'Radio and autoplay keep the queue going',
      'Podcasts and live radio',
    ],
  },
  {
    icon: LibraryIcon,
    title: 'Library',
    lines: [
      'Playlists, likes, albums, uploads and history, written back to YouTube Music',
      'Several accounts at once',
      'Your own music files beside the rest, also offline',
      'Playlists brought over from Spotify',
      'Listening stats, counted on your computer',
      'Private sessions that leave no trace',
    ],
  },
  {
    icon: ComputerIcon,
    title: 'Desktop',
    lines: [
      'Media keys and now playing on every system',
      'Shortcuts for everything, yours to change',
      'Tray icon, and start on login if you like',
      'A Home and a sidebar you arrange yourself',
      'Updates itself',
    ],
  },
  {
    icon: Link04Icon,
    title: 'Connected',
    lines: [
      'Last.fm and ListenBrainz scrobbling',
      'Discord shows what you play',
      'Move the music between computer and phone',
      'Links that open straight in the app',
    ],
  },
]

export default function Notes() {
  return (
    <section className="field pulp py-24 lg:py-36">
      <div className="wrap">
        <div className="grid items-end gap-x-16 gap-y-8 lg:grid-cols-[minmax(0,1fr)_28rem]">
          <Big lines={['No browser', 'inside']} />
          <Rise className="text-xl leading-relaxed text-dim">
            Limusic 2 draws its own window, in Rust, with no browser engine behind it. It opens fast, scrolls smoothly
            and uses about half the memory of the version before.
          </Rise>
        </div>

        <div className="mt-20 grid gap-x-10 gap-y-14 sm:grid-cols-2 lg:mt-28 lg:grid-cols-4">
          {NOTES.map((n, i) => (
            <Rise key={n.title} at={i * 80}>
              <h3 className="display flex items-center gap-3 text-4xl text-pop">
                <HugeiconsIcon icon={n.icon} size={32} strokeWidth={2} />
                {n.title}
              </h3>
              <ul className="mt-5 text-lg leading-snug">
                {n.lines.map(l => (
                  <li key={l} className="border-t border-line py-3">
                    {l}
                  </li>
                ))}
              </ul>
            </Rise>
          ))}
        </div>
        <p className="mt-14 max-w-3xl text-xl leading-relaxed text-dim">
          All of it in more than 25 languages, from Spanish and German to Japanese and Tamil,{' '}
          <a href={WEBLATE_URL} target="_blank" rel="noreferrer" className="font-semibold text-text underline decoration-pop decoration-2 underline-offset-4">
            translated by the people who use it
          </a>
          .
        </p>
      </div>
    </section>
  )
}

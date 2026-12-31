import type { ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  MusicNote01Icon,
  DashboardSpeed01Icon,
  AudioWave01Icon,
  QuoteDownIcon,
  UserMultiple02Icon,
  LibraryIcon,
  Folder01Icon,
  PaintBoardIcon,
  TranslateIcon,
  KeyboardIcon,
  LastFmIcon,
  DiscordIcon,
  Video01Icon,
  Minimize01Icon,
  Mic01Icon,
  ChartHistogramIcon,
  MaximizeScreenIcon,
  ComputerIcon,
  HistoryIcon,
  RefreshIcon,
  PackageIcon,
  WindowsOldIcon,
  Apple01Icon,
  GithubIcon,
  PlayIcon,
  StarIcon,
  SourceCodeIcon,
  Coffee02Icon,
  AndroidIcon,
  ComputerPhoneSyncIcon,
  Download04Icon,
  SmartPhone01Icon,
  Car01Icon,
} from '@hugeicons/core-free-icons'

import Aurora from '@/components/Aurora'
import SplitText from '@/components/SplitText'
import AnimatedContent from '@/components/AnimatedContent'
import FadeContent from '@/components/FadeContent'
import SpotlightCard from '@/components/SpotlightCard'
import { useGitHub, detectOS, REPO_URL, RELEASES_URL, ANDROID_REPO_URL, ANDROID_RELEASES_URL } from '@/lib/github'

import logo from '@/assets/logo.png'
import screenHome from '@/assets/screen-home.webp'
import screenLyrics from '@/assets/screen-lyrics.webp'
import screenArtist from '@/assets/screen-artist.webp'
import screenFolders from '@/assets/screen-folders.webp'
import screenVideo from '@/assets/screen-video.webp'
import screenTogether from '@/assets/screen-listen-together.webp'
import screenMini from '@/assets/screen-mini.webp'
import androidHome from '@/assets/android-home.webp'
import androidPlayer from '@/assets/android-player.webp'
import androidLyrics from '@/assets/android-lyrics.webp'

const SPOTLIGHT = 'rgba(229, 72, 110, 0.16)' as const
const WEBLATE_URL = 'https://hosted.weblate.org/engage/limusic/'
const AUR_URL = 'https://aur.archlinux.org/packages/limusic-bin'
const KOFI_URL = 'https://ko-fi.com/simohypers'
const DISCORD_URL = 'https://discord.gg/jWWydPV3FF'
const BUILD_DOCS_URL = `${REPO_URL}/blob/master/native/README.md#macos-apple-silicon`

const FEATURES = [
  {
    icon: MusicNote01Icon,
    title: 'No ads, ever',
    body: 'Limusic plays the audio stream directly, so there is nothing to interrupt. No ad breaks, no premium subscription.',
  },
  {
    icon: DashboardSpeed01Icon,
    title: 'Light on your PC',
    body: 'Version 2.0 draws its own window, with no browser engine behind it. It opens fast, scrolls smoothly and uses about half the memory of the old app.',
  },
  {
    icon: AudioWave01Icon,
    title: 'Gapless, tuned sound',
    body: 'mpv under the hood: gapless transitions, loudness normalization from YouTube’s own metadata, and a quality setting for when you want to spend less data.',
  },
  {
    icon: QuoteDownIcon,
    title: 'Lyrics that follow along',
    body: 'Synced lyrics scroll with the song, and where the source has word timings the line lights up as it is sung. Translations sit under each line.',
  },
  {
    icon: UserMultiple02Icon,
    title: 'Listen Together',
    body: 'Host a session, share an invite code, and play music in perfect sync with friends.',
  },
  {
    icon: LibraryIcon,
    title: 'Your library, intact',
    body: 'Sign in and your playlists, likes, albums, uploads and history are all there. Every change writes back to YouTube Music.',
  },
  {
    icon: Folder01Icon,
    title: 'Your own files too',
    body: 'Point Limusic at a folder and your local music sits beside the rest, artwork and tags intact, playable with no connection at all.',
  },
  {
    icon: PaintBoardIcon,
    title: 'Make it yours',
    body: 'Accent palettes, custom colors, your own fonts, corner roundness, even the app icon. Or let the colors follow the album cover that is playing.',
  },
  {
    icon: TranslateIcon,
    title: 'Speaks your language',
    body: 'The desktop app ships in more than 25 languages, from Spanish and German to Japanese and Tamil, translated by its users on Weblate.',
  },
]

const EXTRAS = [
  { icon: KeyboardIcon, label: 'Media keys & shortcuts' },
  { icon: LastFmIcon, label: 'Last.fm + ListenBrainz scrobbling' },
  { icon: DiscordIcon, label: 'Discord Rich Presence' },
  { icon: Video01Icon, label: 'Music videos' },
  { icon: Mic01Icon, label: 'Karaoke' },
  { icon: MaximizeScreenIcon, label: 'Theater mode' },
  { icon: Minimize01Icon, label: 'Mini player' },
  { icon: ComputerIcon, label: 'System tray' },
  { icon: HistoryIcon, label: 'Play history' },
  { icon: ChartHistogramIcon, label: 'Listening stats' },
  { icon: RefreshIcon, label: 'Auto-updates' },
]

const SCREENS = [
  {
    eyebrow: 'Lyrics',
    title: 'Sing every word',
    body: 'Synced lyrics stay locked to the music, word by word where the source has the timings. Nine sources are tried in order, starting with Limusic Lyrics, which listeners sync themselves, so coming up empty is rare, and matching goes by the track’s exact length rather than its title. Karaoke takes the vocals out, right on your computer.',
    img: screenLyrics,
    alt: 'Limusic showing word-by-word synced lyrics beside the album cover',
  },
  {
    eyebrow: 'Browse',
    title: 'Go down the rabbit hole',
    body: 'Albums, artists, singles, moods and mixes: the whole YouTube Music catalog. Results preview as you type, Ctrl+K searches from any page, and the colors follow whatever is playing.',
    img: screenArtist,
    alt: 'An artist page in Limusic with the top songs and the latest release',
  },
  {
    eyebrow: 'New in 2.0',
    title: 'Your library, your order',
    body: 'Put playlists, albums, artists and songs in folders, and give each folder its own picture. Pick what Home and the sidebar show, and drag it into the order you like.',
    img: screenFolders,
    alt: 'A folder of playlists and albums in Limusic, with the sidebar open',
  },
  {
    eyebrow: 'Video',
    title: 'Watch it when you feel like it',
    body: 'Turn music videos on and the video plays where the artwork usually sits, with the same gapless audio leading. The Song and Video switch brings the cover back whenever you want it.',
    img: screenVideo,
    alt: 'A music video playing in Limusic, with the switch between song and video above it',
  },
  {
    eyebrow: 'Together',
    title: 'Press play with friends',
    body: 'Start a Listen Together session and send one invite code. Every play, skip and queue change stays in sync, and everyone streams their own audio, so the room only relays the controls.',
    img: screenTogether,
    alt: 'A Listen Together room in Limusic with friends in it',
  },
  {
    eyebrow: 'Mini player',
    title: 'Out of the way, still there',
    body: 'Shrink the window to a small card with the artwork, the controls, and the queue or the lyrics. On Windows and macOS it stays on top while you work. Or go the other way with theater mode: the whole screen, cover on one side, lyrics on the other.',
    img: screenMini,
    alt: 'The Limusic mini player floating over a desktop, showing the next songs',
    narrow: true,
  },
]

const ANDROID_FEATURES = [
  {
    icon: Download04Icon,
    title: 'Downloads',
    body: 'Tap a playlist or album and it is on the phone. Or keep the whole library downloaded as it grows, on Wi-Fi only if you like.',
  },
  {
    icon: ComputerPhoneSyncIcon,
    title: 'Play anywhere',
    body: 'Link the phone to Limusic on your computer, control either one from the other and move the music between them.',
  },
  {
    icon: UserMultiple02Icon,
    title: 'Listen Together',
    body: 'The same rooms as the desktop app, so phones and computers listen in sync.',
  },
  {
    icon: SmartPhone01Icon,
    title: 'Three player styles',
    body: 'Limusic’s Classic, Material 3 Expressive or Apple Music, all tinted by the cover that is playing.',
  },
  {
    icon: Car01Icon,
    title: 'Android Auto',
    body: 'Lock screen and notification controls too, and playback that keeps going in the background.',
  },
]

const PHONES = [
  { img: androidHome, alt: 'The Limusic Android home screen with Shortcuts and Listen again' },
  { img: androidPlayer, alt: 'The Limusic Android player, colored by the album cover' },
  { img: androidLyrics, alt: 'Synced lyrics with romanization on Limusic for Android' },
]

function Phones() {
  return (
    <div className="flex items-end justify-center gap-3 sm:gap-5">
      {PHONES.map((p, i) => (
        <img
          key={p.alt}
          src={p.img}
          alt={p.alt}
          loading="lazy"
          width={540}
          height={1200}
          className={`w-[30%] max-w-[200px] rounded-2xl border border-white/10 shadow-2xl shadow-black/50 sm:rounded-[1.75rem] ${
            i === 1 ? 'mb-10' : ''
          }`}
        />
      ))}
    </div>
  )
}

function Nav({ stars }: { stars: number | null }) {
  return (
    <header className="fixed inset-x-0 top-0 z-50 border-b border-white/5 bg-background/70 backdrop-blur-md">
      <nav className="mx-auto flex h-14 max-w-6xl items-center gap-6 px-4 sm:px-6">
        <a href="#" className="flex items-center gap-2.5 font-semibold tracking-wide">
          <img src={logo} alt="" className="size-6" />
          Limusic
        </a>
        <div className="ml-auto hidden items-center gap-6 text-sm text-muted-foreground sm:flex">
          <a href="#features" className="transition-colors hover:text-foreground">Features</a>
          <a href="#screens" className="transition-colors hover:text-foreground">Screens</a>
          <a href="#android" className="transition-colors hover:text-foreground">Android</a>
          <a href="#download" className="transition-colors hover:text-foreground">Download</a>
          <a href="lyrics/" className="transition-colors hover:text-foreground">Lyrics</a>
        </div>
        <a
          href={DISCORD_URL}
          target="_blank"
          rel="noreferrer"
          aria-label="Discord"
          className="ml-auto flex items-center gap-2 rounded-full border border-white/10 px-3.5 py-1.5 text-sm text-muted-foreground transition-colors hover:border-white/20 hover:text-foreground sm:ml-0"
        >
          <HugeiconsIcon icon={DiscordIcon} size={16} strokeWidth={2} />
          <span className="hidden sm:inline">Discord</span>
        </a>
        <a
          href={REPO_URL}
          target="_blank"
          rel="noreferrer"
          className="-ml-3 flex items-center gap-2 rounded-full border border-white/10 px-3.5 py-1.5 text-sm text-muted-foreground transition-colors hover:border-white/20 hover:text-foreground"
        >
          <HugeiconsIcon icon={GithubIcon} size={16} strokeWidth={2} />
          <span className="hidden sm:inline">GitHub</span>
          {stars !== null && (
            <span className="flex items-center gap-1 text-xs">
              <HugeiconsIcon icon={StarIcon} size={12} strokeWidth={2} />
              {stars}
            </span>
          )}
        </a>
      </nav>
    </header>
  )
}

function Hero({
  version,
  downloadHref,
  osLabel,
  platforms,
  android,
}: {
  version: string | null
  downloadHref: string
  osLabel: string
  platforms: string
  android: boolean
}) {
  return (
    <section className="relative overflow-hidden">
      {!window.matchMedia('(prefers-reduced-motion: reduce)').matches && (
        <div className="absolute inset-0 opacity-50" aria-hidden>
          <Aurora colorStops={['#a3123f', '#ff5d8f', '#5c0a24']} amplitude={1.1} blend={0.55} speed={0.6} />
        </div>
      )}
      <div className="absolute inset-x-0 bottom-0 h-48 bg-gradient-to-b from-transparent to-background" aria-hidden />

      <div className="relative mx-auto max-w-6xl px-4 pt-36 pb-20 text-center sm:px-6 sm:pt-44">
        <FadeContent duration={800}>
          <p className="mx-auto mb-6 w-fit rounded-full border border-white/10 bg-white/5 px-4 py-1.5 text-xs tracking-widest text-muted-foreground uppercase">
            {android ? 'Free · Open source · Desktop & Android' : 'New: Limusic 2.0 · Free · Open source'}
          </p>
        </FadeContent>

        <SplitText
          text="Your music. Ad-free. Native."
          tag="h1"
          splitType="words"
          delay={120}
          duration={1}
          className="font-heading text-4xl font-bold tracking-tight text-balance sm:text-6xl md:text-7xl"
        />

        <FadeContent duration={900} delay={400}>
          <p className="mx-auto mt-6 max-w-2xl text-base text-muted-foreground sm:text-lg">
            {android
              ? 'Limusic is a lightweight YouTube Music player for your phone, and for Linux, Windows and macOS too.'
              : 'Limusic is a lightweight YouTube Music player for your computer and your phone.'}{' '}
            Search anything, hit play, and listen without ads, with your playlists, your library,
            synced lyrics and friends listening along.
            {!android && ' Version 2.0 is a new native app for Linux, Windows and macOS.'}
          </p>
        </FadeContent>

        <FadeContent duration={900} delay={650}>
          <div className="mt-9 flex flex-wrap items-center justify-center gap-4">
            <a
              href={downloadHref}
              className="flex items-center gap-2.5 rounded-full bg-primary-bright px-7 py-3.5 font-semibold text-primary-foreground shadow-lg shadow-primary/40 transition-transform hover:scale-105"
            >
              <HugeiconsIcon icon={PlayIcon} size={20} strokeWidth={2} fill="currentColor" />
              Download for {osLabel}
            </a>
            <a
              href={android ? ANDROID_REPO_URL : REPO_URL}
              target="_blank"
              rel="noreferrer"
              className="flex items-center gap-2.5 rounded-full border border-white/15 px-7 py-3.5 font-medium transition-colors hover:border-white/30 hover:bg-white/5"
            >
              <HugeiconsIcon icon={GithubIcon} size={20} strokeWidth={2} />
              View on GitHub
            </a>
          </div>
          <p className="mt-4 text-sm text-muted-foreground">
            {version ? `Latest release ${version}` : 'Latest release'} · {platforms}
          </p>
        </FadeContent>

        <AnimatedContent distance={80} duration={1.1} delay={0.25} scale={0.96} threshold={0}>
          <div className="mt-16">
            {android ? (
              <Phones />
            ) : (
              <img
                src={screenHome}
                alt="The Limusic home page, with the sidebar open and a song playing"
                width={1920}
                height={1080}
                className="w-full rounded-xl border border-white/10 shadow-[0_0_120px_-24px_var(--primary-bright)]"
              />
            )}
          </div>
        </AnimatedContent>
      </div>
    </section>
  )
}

function Features({ eyebrow }: { eyebrow: string }) {
  return (
    <section id="features" className="mx-auto max-w-6xl scroll-mt-20 px-4 py-24 sm:px-6">
      <FadeContent duration={800}>
        <p className="text-center text-xs font-semibold tracking-widest text-primary-bright uppercase">{eyebrow}</p>
        <h2 className="mx-auto mt-3 max-w-2xl text-center font-heading text-3xl font-bold tracking-tight text-balance sm:text-4xl">
          Everything the web player should have been
        </h2>
      </FadeContent>

      <div className="mt-14 grid gap-5 sm:grid-cols-2 lg:grid-cols-3">
        {FEATURES.map((f, i) => (
          <AnimatedContent key={f.title} distance={40} duration={0.8} delay={(i % 3) * 0.1} threshold={0.15}>
            <SpotlightCard
              spotlightColor={SPOTLIGHT}
              className="h-full !rounded-xl !border-white/10 !bg-card/60 !p-6"
            >
              <div className="mb-4 flex size-11 items-center justify-center rounded-lg bg-primary/15 text-primary-bright">
                <HugeiconsIcon icon={f.icon} size={22} strokeWidth={1.8} />
              </div>
              <h3 className="font-heading text-lg font-semibold">{f.title}</h3>
              <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{f.body}</p>
            </SpotlightCard>
          </AnimatedContent>
        ))}
      </div>

      <FadeContent duration={800} delay={150}>
        <div className="mt-10 flex flex-wrap items-center justify-center gap-3">
          {EXTRAS.map(e => (
            <span
              key={e.label}
              className="flex items-center gap-2 rounded-full border border-white/10 px-4 py-2 text-sm text-muted-foreground"
            >
              <HugeiconsIcon icon={e.icon} size={16} strokeWidth={1.8} className="text-primary-bright" />
              {e.label}
            </span>
          ))}
        </div>
      </FadeContent>
    </section>
  )
}

function Screens() {
  return (
    <section id="screens" className="mx-auto max-w-6xl scroll-mt-20 px-4 py-8 sm:px-6">
      <div className="space-y-24">
        {SCREENS.map((s, i) => (
          <AnimatedContent key={s.title} distance={60} duration={0.9} threshold={0.15}>
            <div className={`flex flex-col items-center gap-8 lg:gap-14 ${i % 2 ? 'lg:flex-row-reverse' : 'lg:flex-row'}`}>
              <div className="lg:w-2/5">
                <p className="text-xs font-semibold tracking-widest text-primary-bright uppercase">{s.eyebrow}</p>
                <h3 className="mt-3 font-heading text-2xl font-bold tracking-tight sm:text-3xl">{s.title}</h3>
                <p className="mt-4 leading-relaxed text-muted-foreground">{s.body}</p>
              </div>
              <div className="lg:w-3/5">
                <img
                  src={s.img}
                  alt={s.alt}
                  loading="lazy"
                  className={`rounded-xl border border-white/10 shadow-2xl shadow-black/50 ${
                    s.narrow ? 'mx-auto w-full max-w-md' : 'w-full'
                  }`}
                />
              </div>
            </div>
          </AnimatedContent>
        ))}
      </div>
    </section>
  )
}

function Android({ info, lead }: { info: ReturnType<typeof useGitHub>; lead: boolean }) {
  return (
    <section id="android" className={`mx-auto max-w-6xl scroll-mt-20 px-4 sm:px-6 ${lead ? 'pt-12' : 'pt-32'}`}>
      <div className="flex flex-col items-center gap-14 lg:flex-row lg:gap-16">
        <FadeContent duration={800} className={lead ? 'mx-auto max-w-2xl' : 'lg:w-1/2'}>
          <p className="text-xs font-semibold tracking-widest text-primary-bright uppercase">Android</p>
          <h2 className="mt-3 font-heading text-3xl font-bold tracking-tight sm:text-4xl">
            {lead ? 'Limusic for Android' : 'In your pocket too'}
          </h2>
          <p className="mt-4 leading-relaxed text-muted-foreground">
            Limusic for Android is a native app with the same ad-free playback, signed in to the
            same YouTube Music library, with word-by-word lyrics, Last.fm, Discord and the themes
            from the desktop.
          </p>

          <ul className="mt-8 space-y-5">
            {ANDROID_FEATURES.map(f => (
              <li key={f.title} className="flex gap-4">
                <div className="flex size-10 shrink-0 items-center justify-center rounded-lg bg-primary/15 text-primary-bright">
                  <HugeiconsIcon icon={f.icon} size={20} strokeWidth={1.8} />
                </div>
                <div>
                  <h3 className="font-heading font-semibold">{f.title}</h3>
                  <p className="mt-1 text-sm leading-relaxed text-muted-foreground">{f.body}</p>
                </div>
              </li>
            ))}
          </ul>

          <div className="mt-9 flex flex-wrap items-center gap-4">
            <a
              href={info.apk ?? ANDROID_RELEASES_URL}
              className="flex items-center gap-2.5 rounded-full bg-primary-bright px-6 py-3 font-semibold text-primary-foreground shadow-lg shadow-primary/40 transition-transform hover:scale-105"
            >
              <HugeiconsIcon icon={AndroidIcon} size={20} strokeWidth={2} />
              Download the APK
            </a>
            <a
              href={ANDROID_REPO_URL}
              target="_blank"
              rel="noreferrer"
              className="flex items-center gap-2.5 rounded-full border border-white/15 px-6 py-3 font-medium transition-colors hover:border-white/30 hover:bg-white/5"
            >
              <HugeiconsIcon icon={GithubIcon} size={20} strokeWidth={2} />
              Source code
            </a>
          </div>
          <p className="mt-4 text-sm text-muted-foreground">
            {info.androidVersion ? `Latest release ${info.androidVersion}` : 'Latest release'} · Android 8.0
            or newer, updates itself
          </p>
        </FadeContent>

        {!lead && (
          <AnimatedContent distance={60} duration={0.9} threshold={0.15} className="w-full lg:w-1/2">
            <Phones />
          </AnimatedContent>
        )}
      </div>
    </section>
  )
}

interface DownloadCard {
  os: string
  icon: typeof PackageIcon
  detected: boolean
  links: { label: string; href: string | null }[]
  note?: ReactNode
}

function Download({ info, os }: { info: ReturnType<typeof useGitHub>; os: string }) {
  const cards: DownloadCard[] = [
    {
      os: 'Linux',
      icon: PackageIcon,
      detected: os === 'linux',
      links: [
        { label: '.AppImage, most distros', href: info.appimage },
        { label: '.deb, Ubuntu and Debian', href: info.deb },
        { label: '.rpm, Fedora', href: info.rpm },
        // Only once a release has them.
        ...(info.arm ? [{ label: 'ARM: all three formats', href: RELEASES_URL }] : []),
        { label: 'AUR, Arch Linux', href: AUR_URL },
      ],
      note: 'Needs Ubuntu 24.04, Debian 13, Fedora 40 or newer (glibc 2.39). The AppImage updates itself and uses your system’s libmpv 2 and WebKitGTK 4.1. The .deb and .rpm install those for you, and you update them by downloading the new one.',
    },
    {
      os: 'Windows',
      icon: WindowsOldIcon,
      detected: os === 'windows',
      links: [
        { label: 'Installer (.exe)', href: info.exe },
        ...(info.portable ? [{ label: 'Portable (.zip)', href: info.portable }] : []),
      ],
      note: 'For Windows 10 and 11. No admin rights needed, and the installed app updates itself.',
    },
    {
      os: 'macOS',
      icon: Apple01Icon,
      detected: os === 'mac',
      links: [
        { label: '.dmg, Apple Silicon', href: info.dmg },
        { label: 'Intel Mac: build from source', href: BUILD_DOCS_URL },
      ],
      note: (
        <>
          Needs macOS 15 or newer. The app updates itself, but it is not signed with an Apple
          certificate, so the first launch needs one Terminal command:{' '}
          <code className="rounded bg-white/10 px-1 py-0.5 text-[11px] break-all">
            xattr -dr com.apple.quarantine /Applications/Limusic.app
          </code>
        </>
      ),
    },
    {
      os: 'Android',
      icon: AndroidIcon,
      detected: os === 'android',
      links: [
        { label: 'APK, most phones', href: info.apk ?? ANDROID_RELEASES_URL },
        { label: 'APK, older 32-bit phones', href: info.apk32 ?? ANDROID_RELEASES_URL },
        { label: 'Universal APK, any device', href: info.apkUniversal ?? ANDROID_RELEASES_URL },
      ],
      note: 'Needs Android 8.0 or newer, and the first one fits nearly every phone. Android asks once to allow installs from your browser, then the app updates itself.',
    },
  ]
  if (os === 'android') cards.unshift(cards.pop()!)

  return (
    <section id="download" className="mx-auto max-w-6xl scroll-mt-20 px-4 py-24 sm:px-6">
      <FadeContent duration={800}>
        <p className="text-center text-xs font-semibold tracking-widest text-primary-bright uppercase">Download</p>
        <h2 className="mt-3 text-center font-heading text-3xl font-bold tracking-tight sm:text-4xl">Get Limusic</h2>
        <p className="mx-auto mt-4 max-w-xl text-center text-muted-foreground">
          Free and open source. Install it, sign in with your YouTube account if you want your
          library, and press play.
        </p>
      </FadeContent>

      <div className="mt-12 grid gap-5 sm:grid-cols-2 xl:grid-cols-4">
        {cards.map((c, i) => (
          <AnimatedContent key={c.os} distance={40} duration={0.8} delay={i * 0.1} threshold={0.15}>
            <div
              className={`flex h-full flex-col rounded-xl border bg-card/60 p-6 ${
                c.detected ? 'border-primary-bright/60 shadow-lg shadow-primary/20' : 'border-white/10'
              }`}
            >
              <div className="flex items-center gap-3">
                <HugeiconsIcon icon={c.icon} size={24} strokeWidth={1.8} className="text-primary-bright" />
                <h3 className="font-heading text-lg font-semibold">{c.os}</h3>
                {c.detected && (
                  <span className="ml-auto rounded-full bg-primary/20 px-2.5 py-0.5 text-xs text-primary-bright">
                    Your system
                  </span>
                )}
              </div>
              <div className="mt-5 flex flex-1 flex-col gap-2.5">
                {c.links.map(l => (
                  <a
                    key={l.label}
                    href={l.href ?? RELEASES_URL}
                    className="rounded-lg border border-white/10 px-4 py-2.5 text-center text-sm font-medium transition-colors hover:border-primary-bright/50 hover:bg-primary/10"
                  >
                    {l.label}
                  </a>
                ))}
              </div>
              {c.note && <p className="mt-4 text-xs leading-relaxed text-muted-foreground">{c.note}</p>}
            </div>
          </AnimatedContent>
        ))}
      </div>

      <p className="mt-8 text-center text-sm text-muted-foreground">
        {info.version && <>Desktop <span className="text-foreground">{info.version}</span> · </>}
        {info.androidVersion && <>Android <span className="text-foreground">{info.androidVersion}</span> · </>}
        All releases for{' '}
        <a href={`${REPO_URL}/releases`} target="_blank" rel="noreferrer" className="underline underline-offset-4 hover:text-foreground">
          desktop
        </a>{' '}
        and{' '}
        <a href={`${ANDROID_REPO_URL}/releases`} target="_blank" rel="noreferrer" className="underline underline-offset-4 hover:text-foreground">
          Android
        </a>
      </p>
    </section>
  )
}

function Community() {
  return (
    <section id="community" className="mx-auto max-w-6xl scroll-mt-20 px-4 pb-24 sm:px-6">
      <FadeContent duration={800}>
        <div className="flex flex-col items-center gap-6 rounded-2xl border border-white/10 bg-card/60 px-6 py-10 text-center sm:flex-row sm:px-10 sm:text-left">
          <HugeiconsIcon icon={DiscordIcon} size={44} strokeWidth={1.6} className="shrink-0 text-primary-bright" />
          <div className="flex-1">
            <h2 className="font-heading text-2xl font-bold tracking-tight">Join the Discord</h2>
            <p className="mt-2 text-muted-foreground">
              Get help, share ideas, and hear about new versions and betas before anyone else.
            </p>
          </div>
          <a
            href={DISCORD_URL}
            target="_blank"
            rel="noreferrer"
            className="flex shrink-0 items-center gap-2.5 rounded-full bg-primary-bright px-6 py-3 font-semibold text-primary-foreground shadow-lg shadow-primary/40 transition-transform hover:scale-105"
          >
            Join the server
          </a>
        </div>
      </FadeContent>
    </section>
  )
}

function Footer() {
  return (
    <footer className="border-t border-white/5">
      <div className="mx-auto flex max-w-6xl flex-col items-center gap-4 px-4 py-10 text-center text-sm text-muted-foreground sm:px-6">
        <div className="flex items-center gap-2 font-semibold text-foreground">
          <img src={logo} alt="" className="size-5" />
          Limusic
        </div>
        <p className="max-w-2xl text-xs leading-relaxed">
          Limusic is an unofficial, open-source client and is not affiliated with or endorsed by
          YouTube or Google. YouTube Music is a trademark of Google LLC.
        </p>
        <div className="flex flex-wrap items-center justify-center gap-5">
          <a href={REPO_URL} target="_blank" rel="noreferrer" className="flex items-center gap-1.5 transition-colors hover:text-foreground">
            <HugeiconsIcon icon={GithubIcon} size={15} strokeWidth={2} /> Source
          </a>
          <a href={ANDROID_REPO_URL} target="_blank" rel="noreferrer" className="flex items-center gap-1.5 transition-colors hover:text-foreground">
            <HugeiconsIcon icon={AndroidIcon} size={15} strokeWidth={2} /> Android source
          </a>
          <a href="lyrics/" className="flex items-center gap-1.5 transition-colors hover:text-foreground">
            <HugeiconsIcon icon={QuoteDownIcon} size={15} strokeWidth={2} /> Lyrics leaderboard
          </a>
          <a href={DISCORD_URL} target="_blank" rel="noreferrer" className="flex items-center gap-1.5 transition-colors hover:text-foreground">
            <HugeiconsIcon icon={DiscordIcon} size={15} strokeWidth={2} /> Discord
          </a>
          <a href={WEBLATE_URL} target="_blank" rel="noreferrer" className="flex items-center gap-1.5 transition-colors hover:text-foreground">
            <HugeiconsIcon icon={TranslateIcon} size={15} strokeWidth={2} /> Translate
          </a>
          <a href={KOFI_URL} target="_blank" rel="noreferrer" className="flex items-center gap-1.5 transition-colors hover:text-foreground">
            <HugeiconsIcon icon={Coffee02Icon} size={15} strokeWidth={2} /> Buy me a coffee
          </a>
          <a href={`${REPO_URL}/blob/master/LICENSE`} target="_blank" rel="noreferrer" className="flex items-center gap-1.5 transition-colors hover:text-foreground">
            <HugeiconsIcon icon={SourceCodeIcon} size={15} strokeWidth={2} /> GPL-3.0
          </a>
        </div>
      </div>
    </footer>
  )
}

export default function App() {
  const info = useGitHub()
  const os = detectOS()
  const android = os === 'android'
  const osLabel = android ? 'Android' : os === 'windows' ? 'Windows' : os === 'mac' ? 'macOS' : 'Linux'
  const downloadHref =
    (android ? info.apk : os === 'windows' ? info.exe : os === 'mac' ? info.dmg : info.appimage) ?? '#download'

  return (
    <>
      <Nav stars={info.stars} />
      <main>
        <Hero
          version={android ? info.androidVersion : info.version}
          downloadHref={downloadHref}
          osLabel={osLabel}
          platforms={android ? 'Android 8.0 or newer' : 'Linux, Windows and macOS'}
          android={android}
        />
        {android && <Android info={info} lead />}
        <Features eyebrow={android ? 'On your computer' : 'Why Limusic'} />
        <Screens />
        {!android && <Android info={info} lead={false} />}
        <Download info={info} os={os} />
        <Community />
      </main>
      <Footer />
    </>
  )
}

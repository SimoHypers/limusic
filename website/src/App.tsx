import { HugeiconsIcon } from '@hugeicons/react'
import { DiscordIcon } from '@hugeicons/core-free-icons'
import { Big, Button, Footer, Nav, Rise } from '@/components/Site'
import Slice from '@/components/Slice'
import Android from '@/home/Android'
import Colors from '@/home/Colors'
import Download from '@/home/Download'
import Gallery from '@/home/Gallery'
import Hero from '@/home/Hero'
import Notes from '@/home/Notes'
import Sing from '@/home/Sing'
import Together from '@/home/Together'
import { detectOS, useGitHub, type OS } from '@/lib/github'
import { DISCORD_URL } from '@/lib/links'

const LABEL: Record<OS, string> = { windows: 'Windows', mac: 'macOS', linux: 'Linux', android: 'Android' }

function Community() {
  return (
    <section className="field ink relative overflow-clip pt-[62vw] pb-10 sm:pt-24 lg:pt-36 lg:pb-16">
      <div className="wrap relative z-10">
        <Big lines={['Come and', 'say hi']} />
        <Rise className="mt-8 max-w-lg sm:max-lg:max-w-[50%] text-xl leading-relaxed text-dim">
          <p>Get help, share ideas, and hear about new versions and betas before anyone else.</p>
          <Button href={DISCORD_URL} external className="mt-8">
            <HugeiconsIcon icon={DiscordIcon} size={24} strokeWidth={2} />
            Join the Discord
          </Button>
        </Rise>
      </div>
      <Slice className="absolute top-[-32vw] right-[-14vw] size-[84vw] sm:inset-y-0 sm:right-[-10vw] sm:my-auto sm:size-[min(42vw,40rem)]" />
    </section>
  )
}

export default function App() {
  const info = useGitHub()
  const os = detectOS()
  const android = os === 'android'
  const file = { android: info.apk, windows: info.exe, mac: info.dmg, linux: info.appimage }[os]
  const version = android ? info.androidVersion : info.version

  return (
    <>
      <Nav home="" stars={info.stars} download="#download" />
      <main className="[--over:14rem] sm:[--over:clamp(12rem,27vw,25rem)]">
        <Hero
          android={android}
          href={file ?? '#download'}
          label={LABEL[os]}
          note={`Free, for ${android ? 'Android 8.0 or newer' : 'Windows, macOS, Linux and Android'}.${version ? ` Version ${version.replace(/^v/, '')}` : ''}`}
        />
        {android && <Android info={info} lead />}
        <Sing under={!android} />
        <Together />
        <Colors />
        <Gallery />
        {!android && <Android info={info} lead={false} />}
        <Notes />
        <Download info={info} os={os} />
        <Community />
      </main>
      <Footer home="" />
    </>
  )
}

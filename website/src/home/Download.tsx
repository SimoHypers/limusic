import type { ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { AndroidIcon, Apple01Icon, ComputerIcon, Download04Icon, SourceCodeIcon, WindowsOldIcon } from '@hugeicons/core-free-icons'
import { Big, Button, Copy, Rise } from '@/components/Site'
import { ANDROID_RELEASES_URL, ANDROID_REPO_URL, RELEASES_URL, REPO_URL, type OS, type RepoInfo } from '@/lib/github'
import { AUR_URL } from '@/lib/links'

const BUILD_DOCS_URL = `${REPO_URL}/blob/master/native/README.md#macos-apple-silicon`
const UNLOCK = 'xattr -dr com.apple.quarantine /Applications/Limusic.app'

interface System {
  os: OS
  name: string
  icon: typeof ComputerIcon
  /* The one most people want comes first. */
  files: [string, string][]
  note: ReactNode
}

function systems(info: RepoInfo): System[] {
  const file = (label: string, url: string | null): [string, string] => [label, url ?? RELEASES_URL]
  const apk = (label: string, url: string | null): [string, string] => [label, url ?? ANDROID_RELEASES_URL]
  return [
    {
      os: 'windows',
      name: 'Windows',
      icon: WindowsOldIcon,
      // The portable and ARM files are listed once a release has them.
      files: [file('Installer (.exe)', info.exe), ...(info.portable ? [file('Portable (.zip)', info.portable)] : [])],
      note: 'For Windows 10 and 11. No admin rights needed, and the installed app updates itself.',
    },
    {
      os: 'mac',
      name: 'macOS',
      icon: Apple01Icon,
      files: [file('Apple Silicon (.dmg)', info.dmg), ['Intel: build from source', BUILD_DOCS_URL]],
      note: (
        <>
          <p>
            Needs macOS 15 or newer. The app updates itself, but it is not signed with an Apple certificate, so the
            first launch needs one Terminal command:
          </p>
          <div className="mt-3 flex flex-wrap items-center gap-3">
            <code className="min-w-0 font-mono text-sm break-all select-all">{UNLOCK}</code>
            <Copy text={UNLOCK} label="Copy" />
          </div>
        </>
      ),
    },
    {
      os: 'linux',
      name: 'Linux',
      icon: ComputerIcon,
      files: [
        file('AppImage, most distros', info.appimage),
        file('.deb, Ubuntu and Debian', info.deb),
        file('.rpm, Fedora', info.rpm),
        ['AUR, Arch Linux', AUR_URL],
        ...(info.arm ? [file('ARM: all three formats', null)] : []),
      ],
      note: 'Needs Ubuntu 24.04, Debian 13, Fedora 40 or newer (glibc 2.39). The AppImage updates itself and uses your system’s libmpv 2 and WebKitGTK 4.1. The .deb and .rpm install those for you, and you update them by downloading the new one.',
    },
    {
      os: 'android',
      name: 'Android',
      icon: AndroidIcon,
      files: [
        apk('APK, most phones', info.apk),
        apk('Older 32-bit phones', info.apk32),
        apk('Universal, any device', info.apkUniversal),
      ],
      note: 'Needs Android 8.0 or newer. Android asks once to allow installs from your browser, then the app updates itself.',
    },
  ]
}

const more = 'font-semibold underline decoration-pop decoration-2 underline-offset-4 hover:decoration-4'

/* Every file is a button of its own size, so none is a thin line of text to aim at. */
function Files({ files }: { files: [string, string][] }) {
  return (
    <ul className="flex flex-wrap gap-2.5">
      {files.map(([label, href]) => (
        <li key={label}>
          <a
            href={href}
            className="inline-flex min-h-11 items-center gap-2 rounded-full bg-text/10 px-4.5 py-2 font-semibold transition-colors hover:bg-pop hover:text-on-pop"
          >
            <HugeiconsIcon
              icon={label.includes('source') ? SourceCodeIcon : Download04Icon}
              size={18}
              strokeWidth={2.2}
              className="shrink-0"
            />
            {label}
          </a>
        </li>
      ))}
    </ul>
  )
}

export default function Download({ info, os }: { info: RepoInfo; os: OS }) {
  const all = systems(info)
  const mine = all.find(s => s.os === os)!
  return (
    <section id="download" className="field ink py-24 lg:py-36">
      <div className="wrap">
        <Big lines={['Get Limusic']} className="text-[clamp(3.4rem,13.4vw,14rem)]" />

        <div className="mt-12 grid items-start gap-x-16 gap-y-14 lg:mt-16 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]">
          <Rise className="field crimson rounded-3xl p-7 sm:p-10">
            <h3 className="display flex items-center gap-4 text-5xl sm:gap-5 sm:text-7xl">
              <HugeiconsIcon icon={mine.icon} strokeWidth={1.8} className="size-[0.85em]" />
              {mine.name}
            </h3>
            <div className="mt-8 flex flex-col items-start gap-5">
              <Button href={mine.files[0][1]} className="max-sm:w-full">
                <HugeiconsIcon icon={Download04Icon} size={22} strokeWidth={2.2} />
                {mine.files[0][0]}
              </Button>
              {mine.files.length > 1 && (
                <Files files={mine.files.slice(1)} />
              )}
            </div>
            <div className="mt-8 max-w-xl leading-relaxed text-dim">{mine.note}</div>
          </Rise>

          <ul>
            {all
              .filter(s => s !== mine)
              .map(s => (
                <li key={s.os} className="border-t border-line py-9 first:border-t-0 first:pt-0">
                  <h3 className="flex items-center gap-3 text-3xl font-bold tracking-tight">
                    <HugeiconsIcon icon={s.icon} size={30} strokeWidth={2} />
                    {s.name}
                  </h3>
                  <div className="mt-4">
                    <Files files={s.files} />
                  </div>
                  <div className="mt-4 max-w-2xl leading-relaxed text-dim">{s.note}</div>
                </li>
              ))}
          </ul>
        </div>

        <p className="mt-12 text-lg text-dim">
          {info.version && <>Desktop {info.version}. </>}
          {info.androidVersion && <>Android {info.androidVersion}. </>}
          Every release, for{' '}
          <a href={`${REPO_URL}/releases`} target="_blank" rel="noreferrer" className={more}>
            desktop
          </a>{' '}
          and{' '}
          <a href={`${ANDROID_REPO_URL}/releases`} target="_blank" rel="noreferrer" className={more}>
            Android
          </a>
          .
        </p>
      </div>
    </section>
  )
}

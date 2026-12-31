import { HugeiconsIcon } from '@hugeicons/react'
import { AndroidIcon, Car01Icon, DownloadCircle01Icon, GithubIcon, LaptopPhoneSyncIcon, PaintBoardIcon } from '@hugeicons/core-free-icons'
import { Big, Button, Rise } from '@/components/Site'
import { ANDROID_RELEASES_URL, ANDROID_REPO_URL, type RepoInfo } from '@/lib/github'
import { PHONES } from './phones'

const FEATURES = [
  { icon: DownloadCircle01Icon, title: 'Downloads', body: 'Tap a playlist or album and it is on the phone. Or keep the whole library downloaded as it grows, on Wi-Fi only if you like.' },
  { icon: LaptopPhoneSyncIcon, title: 'Play anywhere', body: 'Link the phone to Limusic on your computer, control either one from the other and move the music between them.' },
  { icon: PaintBoardIcon, title: 'Three player styles', body: 'Classic, Material 3 Expressive or Immersive, all tinted by the cover that is playing.' },
  { icon: Car01Icon, title: 'In the car', body: 'Android Auto, lock screen and notification controls, and playback that keeps going in the background.' },
]

/* `lead` is on a phone, right under the hero that already shows the three screens. */
export default function Android({ info, lead }: { info: RepoInfo; lead: boolean }) {
  return (
    <section id="android" className={`field crimson overflow-clip ${lead ? 'pt-16 pb-24' : 'pt-24 lg:pt-36'}`}>
      <div className="wrap grid gap-x-16 gap-y-14 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.1fr)]">
        <div className={lead ? '' : 'lg:pb-36'}>
          <Big lines={['In your', 'pocket too']} className="text-[clamp(3rem,8.2vw,8.25rem)]" />
          <Rise>
            <p className="mt-8 max-w-[34rem] text-xl leading-relaxed text-dim">
              Limusic for Android is an app of its own: ad-free, signed in to the same library, with the lyrics, themes
              and scrobbling from the desktop.
            </p>
            <dl className="mt-10 grid gap-x-10 gap-y-7 sm:grid-cols-2">
              {FEATURES.map(f => (
                <div key={f.title}>
                  <dt className="flex items-center gap-2.5 text-xl font-semibold">
                    <HugeiconsIcon icon={f.icon} size={24} strokeWidth={2} className="shrink-0 text-pop" />
                    {f.title}
                  </dt>
                  <dd className="mt-1 leading-relaxed text-dim">{f.body}</dd>
                </div>
              ))}
            </dl>
            <div className="mt-10 flex flex-wrap gap-3">
              <Button href={info.apk ?? ANDROID_RELEASES_URL}>
                <HugeiconsIcon icon={AndroidIcon} size={22} strokeWidth={2} />
                Download the APK
              </Button>
              <Button href={ANDROID_REPO_URL} kind="line" external>
                <HugeiconsIcon icon={GithubIcon} size={22} strokeWidth={2} />
                Source
              </Button>
            </div>
            <p className="mt-4 text-dim">
              {info.androidVersion && `${info.androidVersion}, `}Android 8.0 or newer, updates itself
            </p>
          </Rise>
        </div>
        {!lead && (
          /* Cut off by the foot of the field, like phones standing in a pocket. */
          <div className="relative flex w-full items-end justify-center self-end max-lg:mx-auto max-lg:max-w-2xl lg:-mr-12">
            {PHONES.map((p, i) => (
              <Rise key={p.alt} at={[160, 0, 240][i]} className={['-mr-[9%] -mb-[12%] w-[38%]', 'z-10 -mb-[8%] w-[45%]', '-mb-[20%] -ml-[9%] w-[38%]'][i]}>
                <img
                  src={p.img}
                  alt={p.alt}
                  loading="lazy"
                  width={540}
                  height={1200}
                  className="w-full rounded-xl shadow-[0_36px_70px_-20px_rgb(0_0_0/0.7)] sm:rounded-[1.6rem]"
                />
              </Rise>
            ))}
          </div>
        )}
      </div>
    </section>
  )
}

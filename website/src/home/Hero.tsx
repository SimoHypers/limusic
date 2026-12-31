import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, Download04Icon } from '@hugeicons/core-free-icons'
import { Big, Button } from '@/components/Site'
import Slice from '@/components/Slice'
import shot from '@/assets/app-home.webp'
import { PHONES } from './phones'

/* The window lies over the edge between this field and the next: `--over` is how much of it hangs
   below, which the next section makes room for. */
export default function Hero({ href, label, note, android }: { href: string; label: string; note: string; android: boolean }) {
  return (
    <section className="field crimson relative z-10">
      <div className="wrap relative pt-28 sm:pt-32">
        <Big
          as="h1"
          lines={['YouTube Music,', 'without the ads']}
          className="relative z-10 text-[13.4vw] sm:text-[clamp(5rem,10.2vw,12rem)]"
        />
        <div className="relative z-10 mt-6 max-w-xl sm:mt-7 lg:max-w-[34rem]">
          <p className="text-xl leading-snug text-balance text-dim sm:text-2xl sm:leading-snug">
            {android
              ? 'Limusic is a free, open-source player for your phone and your computer. Your library, your playlists, and lyrics that sing along.'
              : 'Limusic is a free, open-source player for your computer and your phone. Your library, your playlists, and lyrics that sing along.'}
          </p>
          <div className="mt-8 flex flex-wrap gap-3">
            <Button href={href}>
              <HugeiconsIcon icon={Download04Icon} size={22} strokeWidth={2.2} />
              Download for {label}
            </Button>
            <Button href="#download" kind="line">
              Other systems
              <HugeiconsIcon icon={ArrowDown01Icon} size={20} strokeWidth={2.2} />
            </Button>
          </div>
          <p className="mt-4 text-dim">{note}</p>
        </div>

        <div className={android ? 'relative mt-28' : 'relative mt-24 mb-[calc(var(--over)*-1)] sm:mt-14'}>
          <div className="unsleeve absolute right-[-26%] bottom-full mb-[-46vw] w-[72vw] sm:right-[-12%] sm:mb-[calc(min(23vw,17rem)-min(44vw,46rem))] sm:w-[min(44vw,46rem)]">
            <Slice className="w-full" />
          </div>
          {android ? (
            <div className="settle relative -mx-2 grid grid-cols-3 items-start gap-2 [animation-delay:.35s]">
              {PHONES.map((p, i) => (
                <img
                  key={p.alt}
                  src={p.img}
                  alt={p.alt}
                  width={540}
                  height={1200}
                  className={`rounded-xl shadow-[0_24px_60px_-12px_rgb(0_0_0/0.6)] ${['mt-10', '', 'mt-16'][i]}`}
                />
              ))}
            </div>
          ) : (
            <img
              src={shot}
              alt="Limusic's home page with shortcuts, mixes and new releases, and a song playing"
              width={2000}
              height={1250}
              fetchPriority="high"
              className="settle relative w-[46rem] max-w-none rounded-[10px] shadow-[0_40px_90px_-20px_rgb(0_0_0/0.75)] [animation-delay:.35s] sm:w-full sm:rounded-2xl"
            />
          )}
        </div>
      </div>
    </section>
  )
}

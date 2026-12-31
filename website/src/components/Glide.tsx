// The full stop of the page's headline. It leaves the headline as the page scrolls, waits in the
// corner as the way back to the top, and ends as the full stop of the wordmark in the footer.
import { useEffect, useRef, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowUp02Icon } from '@hugeicons/core-free-icons'
import { still } from '@/lib/seen'

type Spot = { x: number; y: number; w: number; h: number }

const clamp = (n: number) => Math.max(0, Math.min(1, n))
const ease = (n: number) => n * n * (3 - 2 * n)
const mix = (a: Spot, b: Spot, t: number): Spot => ({
  x: a.x + (b.x - a.x) * t,
  y: a.y + (b.y - a.y) * t,
  w: a.w + (b.w - a.w) * t,
  h: a.h + (b.h - a.h) * t,
})

/* The middle and the size of the place a `Dot` with `glide` keeps for this one. */
function spot(where: string): Spot | null {
  const r = document.querySelector(`${where} [data-dot]`)?.getBoundingClientRect()
  return r ? { x: r.left + r.width / 2, y: r.top + r.height / 2, w: r.width, h: r.height } : null
}

export default function Glide() {
  const ref = useRef<HTMLButtonElement>(null)
  const [shown, setShown] = useState(false)
  // Still (nearly) in the headline, where there is no top to go back to.
  const [home, setHome] = useState(true)

  useEffect(() => {
    const el = ref.current!
    let raf = 0
    let landed = false
    const place = () => {
      raf = 0
      const W = document.documentElement.clientWidth
      const H = innerHeight
      const size = W < 640 ? 44 : 48
      const rest = { x: W - 16 - size / 2, y: H - 20 - size / 2, w: size, h: size }
      const end = document.documentElement.scrollHeight - H
      const from = spot('h1')
      const to = spot('footer') ?? rest
      // How much scrolling each half of the way takes.
      const first = Math.max(1, Math.min(from ? from.y + scrollY - 90 : 240, 460, end / 2))
      const last = Math.max(1, Math.min(H / 2, 420, end / 2))
      let t = clamp(scrollY / first)
      let u = clamp((scrollY - end + last) / last)
      if (still()) [t, u] = [Math.round(t), Math.round(u)]
      const at = mix(mix(from ?? rest, rest, ease(t)), to, ease(u))

      // It takes the colors of the field it is over.
      const over = [...document.querySelectorAll('.field')]
        .filter(f => {
          const r = f.getBoundingClientRect()
          return at.x >= r.left && at.x <= r.right && at.y >= r.top && at.y <= r.bottom
        })
        .pop()
      if (over) {
        const css = getComputedStyle(over)
        for (const name of ['--pop', '--on-pop', '--ground']) el.style.setProperty(name, css.getPropertyValue(name))
      }
      el.style.width = `${at.w}px`
      el.style.height = `${at.h}px`
      el.style.translate = `${at.x - at.w / 2}px ${at.y - at.h / 2}px`
      // Off its two words it wears a ring of the ground, so it stays apart from a picture under it.
      el.style.setProperty('--ring', `${5 * Math.min(1, t * 5) * (1 - u)}px`)
      setHome(t < 0.5)
      setShown(landed && (!!from || t > 0.5))
    }
    const soon = () => void (raf ||= requestAnimationFrame(place))
    // The headline comes up first, then its stop lands.
    const timer = setTimeout(() => {
      landed = true
      soon()
    }, still() ? 0 : 900)
    const ro = new ResizeObserver(soon)
    ro.observe(document.body)
    const events = ['scroll', 'resize', 'animationend', 'change', 'dot']
    for (const e of events) addEventListener(e, soon, { passive: true })
    soon()
    return () => {
      clearTimeout(timer)
      cancelAnimationFrame(raf)
      ro.disconnect()
      for (const e of events) removeEventListener(e, soon)
    }
  }, [])

  return (
    <button
      ref={ref}
      type="button"
      onClick={e => {
        // Up there it is part of the headline again, and nothing to stand on.
        e.currentTarget.blur()
        scrollTo({ top: 0 })
      }}
      tabIndex={home ? -1 : 0}
      aria-hidden={home}
      aria-label="Back to the top"
      title={home ? undefined : 'Back to the top'}
      className={`group fixed top-0 left-0 z-40 rounded-[44%] before:absolute before:-inset-3 ${home ? 'pointer-events-none' : ''}`}
    >
      <span
        className={`flex size-full items-center justify-center rounded-[44%] bg-pop text-on-pop shadow-[0_0_0_var(--ring)_var(--ground)] transition-[scale,background-color] duration-500 ease-[cubic-bezier(.34,1.5,.64,1)] ${
          shown ? 'group-hover:scale-[1.18] group-active:scale-95' : 'scale-0'
        }`}
      >
        <HugeiconsIcon
          icon={ArrowUp02Icon}
          strokeWidth={2.6}
          className={`size-[56%] transition-[opacity,translate] duration-300 ease-out ${
            home
              ? 'translate-y-1/3 opacity-0'
              : 'translate-y-1/3 opacity-0 group-hover:translate-y-0 group-hover:opacity-100 group-focus-visible:translate-y-0 group-focus-visible:opacity-100 [@media(hover:none)]:translate-y-0 [@media(hover:none)]:opacity-100'
          }`}
        />
      </span>
    </button>
  )
}

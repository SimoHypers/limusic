import { useEffect, useRef } from 'react'
import { still } from '@/lib/seen'

/* The lime slice of the project's banner, face on: a rind, and ten segments in the banner's two
   greens. What shows between them is the ground it lies on. */
const N = 10
const OUTER = 83
const GAP = 7
const ROUND = 5
const segments = Array.from({ length: N }, (_, i) => {
  const mid = (i * 2 * Math.PI) / N
  const half = Math.PI / N
  // Each segment is drawn smaller by half its own outline, which rounds the corners.
  const g = (GAP + ROUND) / 2
  const r = OUTER - ROUND / 2
  const tip = g / Math.sin(half)
  const a = half - Math.asin(g / r)
  const at = (radius: number, angle: number) =>
    `${(radius * Math.cos(angle)).toFixed(2)} ${(radius * Math.sin(angle)).toFixed(2)}`
  return `M${at(tip, mid)}L${at(r, mid - a)}A${r} ${r} 0 0 1 ${at(r, mid + a)}Z`
})

/* It turns like a record on a deck, and scrolling pushes it along, backwards when going up. */
export default function Slice({ className = '', seconds = 26 }: { className?: string; seconds?: number }) {
  const ref = useRef<SVGSVGElement>(null)
  useEffect(() => {
    if (still()) return
    const spin = ref.current!.animate([{ rotate: '0deg' }, { rotate: '360deg' }], {
      duration: seconds * 1000,
      iterations: Infinity,
    })
    // Far from the start, so a push backwards has somewhere to go.
    spin.currentTime = seconds * 1e6
    let raf = 0
    let push = 0
    let lastY = scrollY
    const ease = () => {
      push *= 0.94
      spin.playbackRate = 1 + push
      raf = Math.abs(push) > 0.02 ? requestAnimationFrame(ease) : 0
    }
    const onScroll = () => {
      push = Math.max(-16, Math.min(16, push + (scrollY - lastY) * 0.06))
      lastY = scrollY
      raf ||= requestAnimationFrame(ease)
    }
    const io = new IntersectionObserver(([e]) => {
      if (e.isIntersecting) {
        lastY = scrollY
        spin.play()
        addEventListener('scroll', onScroll, { passive: true })
      } else {
        spin.pause()
        removeEventListener('scroll', onScroll)
      }
    })
    io.observe(ref.current!)
    return () => {
      io.disconnect()
      removeEventListener('scroll', onScroll)
      cancelAnimationFrame(raf)
      spin.cancel()
    }
  }, [seconds])

  return (
    <svg ref={ref} viewBox="-100 -100 200 200" aria-hidden className={`will-change-transform ${className}`}>
      <circle r="94" fill="none" stroke="#8ae500" strokeWidth="12" />
      {segments.map((d, i) => (
        <path
          key={i}
          d={d}
          fill={i % 2 ? '#c2ff80' : '#8ae500'}
          stroke={i % 2 ? '#c2ff80' : '#8ae500'}
          strokeWidth={ROUND}
          strokeLinejoin="round"
        />
      ))}
    </svg>
  )
}

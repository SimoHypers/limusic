import { useEffect, useRef, useState } from 'react'

export const still = () => matchMedia('(prefers-reduced-motion: reduce)').matches

/* True from the first time the element is well inside the window. */
export function useSeen<T extends Element>(margin = '0px 0px -12% 0px') {
  const ref = useRef<T>(null)
  const [seen, setSeen] = useState(false)
  useEffect(() => {
    const io = new IntersectionObserver(
      ([e]) => {
        if (!e.isIntersecting) return
        setSeen(true)
        io.disconnect()
      },
      { rootMargin: margin },
    )
    io.observe(ref.current!)
    return () => io.disconnect()
  }, [margin])
  return [ref, seen] as const
}

/* Whether the element is on screen right now, for what should rest while it is not. */
export function useOnScreen<T extends Element>() {
  const ref = useRef<T>(null)
  const [on, setOn] = useState(false)
  useEffect(() => {
    const io = new IntersectionObserver(([e]) => setOn(e.isIntersecting))
    io.observe(ref.current!)
    return () => io.disconnect()
  }, [])
  return [ref, on] as const
}

import { motion } from 'motion/react'
import { LOGO_PATHS, LOGO_VIEWBOX } from '../../aperio-dashboard/src/lib/logo.ts'

export function Logo({ size }: { size: number }) {
  return (
    <svg viewBox={LOGO_VIEWBOX} width={size} height={size} fill="currentColor" aria-hidden="true">
      {LOGO_PATHS.map((d) => (
        <path key={d.slice(0, 24)} d={d} />
      ))}
    </svg>
  )
}

/** The mark as it is drawn: its lines first, and then its colour. */
export function DrawnLogo({ size }: { size: number }) {
  return (
    <svg viewBox={LOGO_VIEWBOX} width={size} height={size} aria-hidden="true">
      {LOGO_PATHS.map((d, n) => (
        <motion.path
          key={d.slice(0, 24)}
          d={d}
          stroke="currentColor"
          strokeWidth={7}
          fill="currentColor"
          initial={{ pathLength: 0, fillOpacity: 0 }}
          animate={{ pathLength: 1, fillOpacity: 1 }}
          transition={{
            pathLength: { duration: 1.1, ease: 'easeInOut', delay: n * 0.18 },
            fillOpacity: { duration: 0.5, delay: 0.7 + n * 0.18 },
          }}
        />
      ))}
    </svg>
  )
}

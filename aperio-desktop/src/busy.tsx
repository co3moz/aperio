// Saying that something is being done. Most of it is over before anybody could
// read that, so nothing is shown for a moment; and now and then something else
// has to have its say first, which is said when it takes long.

import { AnimatePresence, motion } from 'motion/react'
import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from 'react'
import { t } from './i18n.ts'
import { Orbit, SPRING, Ticker } from './moves.tsx'

/** Shorter than this, it is not mentioned. */
const PATIENCE = 250
/** Longer than this, it is explained. */
const LONG = 4000

type Run = <T>(what: string, work: () => Promise<T>) => Promise<T>

const Busy = createContext<Run>((_, work) => work())

/** Runs something under a screen that says `what` is being done. */
export const useBusy = () => useContext(Busy)

export function BusyScreen({ children }: { children: ReactNode }) {
  const [what, setWhat] = useState<string | null>(null)
  const run = useCallback<Run>(async (say, work) => {
    const timer = setTimeout(() => setWhat(say), PATIENCE)
    try {
      return await work()
    } finally {
      clearTimeout(timer)
      setWhat(null)
    }
  }, [])
  return (
    <Busy value={run}>
      {children}
      <AnimatePresence>
        {what && (
          <motion.div
            className="busy"
            role="status"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0, transition: { duration: 0.2 } }}
          >
            <motion.div
              initial={{ scale: 0.7, y: 20 }}
              animate={{ scale: 1, y: 0 }}
              exit={{ scale: 1.15 }}
              transition={SPRING}
            >
              <Orbit size={56} />
              <Explained what={what} />
            </motion.div>
          </motion.div>
        )}
      </AnimatePresence>
    </Busy>
  )
}

function Explained({ what }: { what: string }) {
  const [long, setLong] = useState(false)
  useEffect(() => {
    const timer = setTimeout(() => setLong(true), LONG)
    return () => clearTimeout(timer)
  }, [])
  return (
    <>
      <h2>{what}</h2>
      <p className="lead">
        <Ticker
          text={
            long
              ? t('Your security software may be looking at Aperio first. It does that once.')
              : t('One moment…')
          }
        />
      </p>
    </>
  )
}

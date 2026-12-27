// Who asked for what, and what came of it: the last few, while somebody is
// looking.

import { AnimatePresence, motion } from 'motion/react'
import { useEffect, useState } from 'react'
import { useAccount, type Request } from './api.ts'
import { t } from './i18n.ts'
import { SPRING } from './moves.tsx'

const EVERY = 1500
const SHOWN = 30

export function Requests({ service }: { service: string }) {
  const account = useAccount()
  const [requests, setRequests] = useState<Request[] | null>(null)
  useEffect(() => {
    let gone = false
    let timer: ReturnType<typeof setTimeout>
    const look = async () => {
      if (!document.hidden) {
        const all = await account.requests().catch(() => null)
        if (gone) return
        const own = (all ?? []).filter((r) => r.service === service)
        setRequests(own.slice(-SHOWN).reverse())
      }
      timer = setTimeout(look, EVERY)
    }
    void look()
    return () => {
      gone = true
      clearTimeout(timer)
    }
  }, [account, service])

  if (!requests) return <div className="shimmer" />
  if (!requests.length) {
    return (
      <small>
        {t('Nobody has asked for anything yet. What the server answers from its cache is not listed.')}
      </small>
    )
  }
  return (
    <ul className="requests">
      <AnimatePresence initial={false}>
        {requests.map((r) => (
          <motion.li
            key={r.id}
            layout="position"
            initial={{ opacity: 0, x: -24, height: 0 }}
            animate={{ opacity: 1, x: 0, height: 'auto' }}
            exit={{ opacity: 0 }}
            transition={SPRING}
          >
            <code data-kind={kindOf(r.status)}>{r.status ?? '…'}</code>
            <span className="path" title={`${r.method} ${r.path}`}>
              {r.method !== 'GET' && <b>{r.method}</b>} {r.path}
            </span>
            <small>
              {[
                r.visitor,
                r.took !== null && `${r.took} ms`,
                new Date(r.at).toLocaleTimeString(),
              ]
                .filter(Boolean)
                .join(' · ')}
            </small>
          </motion.li>
        ))}
      </AnimatePresence>
    </ul>
  )
}

const kindOf = (status: number | null) =>
  status === null ? 'open' : status >= 500 ? 'error' : status >= 400 ? 'refused' : 'fine'

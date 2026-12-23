// Letting the other computers of the server connect to something here: which
// program, and how.

import { ArrowLeftIcon, RefreshCwIcon } from 'lucide-react'
import { useCallback, useEffect, useState, type FormEvent } from 'react'
import { api, refusalOf, type LocalServer, type Offer, type Protocol, type Refusal } from './api.ts'
import { t } from './i18n.ts'
import { Field, Problem, Toggle } from './parts.tsx'

interface OfferProps {
  /** The offer being changed, or null to pick a new one. */
  offer: Offer | null
  onClose: () => void
}

export function OfferEditor({ offer, onClose }: OfferProps) {
  const [picked, setPicked] = useState(offer)
  const pick = (title: string, target: string, protocol: Protocol) =>
    setPicked({ id: '', title, target, protocol, encrypted: false, secret: null, on: true })
  return (
    <main className="editor">
      <button type="button" className="back" onClick={onClose}>
        <ArrowLeftIcon size={18} /> {t('Back')}
      </button>
      {picked ? (
        <Details offer={picked} isNew={!offer} onClose={onClose} />
      ) : (
        <PickServer onPick={pick} />
      )}
    </main>
  )
}

function PickServer(props: {
  onPick: (title: string, target: string, protocol: Protocol) => void
}) {
  const [servers, setServers] = useState<LocalServer[] | null>(null)
  const [other, setOther] = useState('')
  const look = useCallback(() => {
    setServers(null)
    api.localServers().then(setServers, () => setServers([]))
  }, [])
  useEffect(look, [look])
  // A port alone is one of this computer.
  const target = /^\d+$/.test(other.trim()) ? `localhost:${other.trim()}` : other.trim()

  return (
    <>
      <div className="title">
        <h1>{t('Connect to what?')}</h1>
        <button
          type="button"
          className="quiet"
          title={t('Look again')}
          aria-label={t('Look again')}
          onClick={look}
        >
          <RefreshCwIcon size={18} />
        </button>
      </div>
      {servers?.length === 0 && (
        <p className="lead">
          {t('Nothing that can be shared is running. Start your program, then look again.')}
        </p>
      )}
      <form
        className="other"
        onSubmit={(e) => {
          e.preventDefault()
          props.onPick(target, target, 'tcp')
        }}
      >
        <h2>{t('Its port, when you know it')}</h2>
        <div className="row">
          <input
            aria-label={t('Port or address')}
            placeholder={t('Port or address')}
            spellCheck={false}
            value={other}
            onChange={(e) => setOther(e.target.value)}
          />
          <button type="submit" disabled={!/:\d+$/.test(target)}>
            {t('Continue')}
          </button>
        </div>
      </form>
      <ul className="programs">
        {servers?.map((s) => (
          <li key={s.port}>
            <button
              type="button"
              onClick={() => props.onPick(s.known ?? s.name, `localhost:${s.port}`, s.protocol)}
            >
              <strong>{s.known ?? s.name}</strong>
              <span>
                {s.known && s.known.toLowerCase() !== s.name.toLowerCase() && `${s.name} · `}
                {t('port {port}', { port: s.port })}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </>
  )
}

const PROTOCOLS: { value: Protocol; title: string }[] = [
  { value: 'tcp', title: 'TCP, as most programs' },
  { value: 'udp', title: 'UDP, as some games' },
  { value: 'tcp/udp', title: 'Both' },
]

function Details(props: { offer: Offer; isNew: boolean; onClose: () => void }) {
  const [offer, setOffer] = useState(props.offer)
  const [busy, setBusy] = useState(false)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const put = (part: Partial<Offer>) => setOffer({ ...offer, ...part })

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    setBusy(true)
    setRefusal(null)
    try {
      await api.saveOffer(offer)
      props.onClose()
    } catch (e) {
      setRefusal(refusalOf(e))
      setBusy(false)
    }
  }

  return (
    <form onSubmit={submit}>
      <Field label={t('Name')} hint={t('The others see it under this name')}>
        <input
          value={offer.title}
          onChange={(e) => put({ title: e.target.value })}
          autoFocus
          maxLength={60}
        />
      </Field>
      <div className="row">
        <Field label={t('Where it is')}>
          <input
            value={offer.target}
            spellCheck={false}
            onChange={(e) => put({ target: e.target.value })}
          />
        </Field>
        <Field label={t('Kind')}>
          <select
            value={offer.protocol}
            onChange={(e) => put({ protocol: e.target.value as Protocol })}
          >
            {PROTOCOLS.map((p) => (
              <option key={p.value} value={p.value}>
                {t(p.title)}
              </option>
            ))}
          </select>
        </Field>
      </div>
      {offer.protocol === 'tcp' && (
        <Toggle
          label={t('Encrypt it so that the server cannot read it')}
          on={offer.encrypted}
          onChange={(encrypted) => put({ encrypted })}
        />
      )}
      {offer.protocol === 'tcp' && offer.encrypted && (
        <Field label={t('Secret')} hint={t('Optional. The others need the same one')}>
          <input
            value={offer.secret ?? ''}
            onChange={(e) => put({ secret: e.target.value })}
            autoComplete="off"
          />
        </Field>
      )}
      <p className="lead">
        {t(
          'Computers on this server can connect to it when their token allows it. In their Aperio it is under "A shared connection".',
        )}
      </p>
      <Problem refusal={refusal} />
      <button type="submit" className="primary" disabled={busy}>
        {props.isNew ? t('Share') : t('Save')}
      </button>
    </form>
  )
}

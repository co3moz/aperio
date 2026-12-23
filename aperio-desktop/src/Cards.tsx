// The cards on the first screen: one for every website, one for everything
// other computers may connect to, and one for everything that is used.

import { CheckIcon, CopyIcon, ExternalLinkIcon, PencilIcon, Trash2Icon } from 'lucide-react'
import { useEffect, useState, type ReactNode } from 'react'
import { groupsOf } from './advanced.ts'
import {
  api,
  refusalOf,
  type ConnectionView,
  type OfferView,
  type Refusal,
  type ServiceView,
  type Source,
  type Status,
} from './api.ts'
import { t } from './i18n.ts'
import { Problem } from './parts.tsx'

interface Actions {
  onEdit: () => void
  onChanged: () => void
}

export function whereIs(source: Source): string {
  switch (source.kind) {
    case 'port':
      return `localhost:${source.port}`
    case 'folder':
      return source.path
    case 'address':
      return source.url
  }
}

export function ServiceCard({ service, ...actions }: { service: ServiceView } & Actions) {
  const { source, status, hostname, on } = service
  const groups = groupsOf(service.settings ?? {}).map((group) => t(group))
  return (
    <Card
      title={service.title}
      about={[whereIs(source), ...groups].join(' · ')}
      on={on}
      status={status}
      asleep={service.asleep}
      state={stateOf(service)}
      switchLabel={t('Share {title}', { title: service.title })}
      question={t('Delete {title}? Its address may go to someone else.', {
        title: service.title,
      })}
      onSwitch={() => api.switchService(service.id, !on)}
      onDelete={() => api.removeService(service.id)}
      {...actions}
    >
      {on && status?.state !== 'problem' && (
        <Address
          address={hostname}
          waiting={t('Getting an address…')}
          onOpen={() => api.openService(service.id)}
          openable={status?.state === 'up'}
        />
      )}
      {service.asleep && status?.state !== 'problem' && (
        <p className="caution">
          {t('Nothing is running there, so visitors get an error. Start your program.')}
        </p>
      )}
      {service.notice && status?.state === 'up' && (
        <Problem refusal={{ reason: service.notice, message: '' }} />
      )}
    </Card>
  )
}

export function OfferCard({ offer, ...actions }: { offer: OfferView } & Actions) {
  const { id, title, target, protocol, status, on } = offer
  const up = status?.state === 'up'
  return (
    <Card
      title={title}
      about={protocol === 'tcp' ? target : `${target} · ${protocol.toUpperCase()}`}
      on={on}
      status={status}
      asleep={offer.asleep}
      state={on ? (up ? t('For computers on this server') : t('Connecting…')) : t('Not shared')}
      switchLabel={t('Share {title}', { title })}
      question={t('Delete {title}? The others cannot connect to it any more.', { title })}
      onSwitch={() => api.switchOffer(id, !on)}
      onDelete={() => api.removeOffer(id)}
      {...actions}
    >
      {offer.asleep && status?.state !== 'problem' && (
        <p className="caution">
          {t('Nothing is running there, so nobody can connect. Start your program.')}
        </p>
      )}
    </Card>
  )
}

export function ConnectionCard({
  connection,
  ...actions
}: { connection: ConnectionView } & Actions) {
  const { title, tunnel, status, port, on } = connection
  return (
    <Card
      title={title}
      about={tunnel.replace(/^master@/, '')}
      on={on}
      status={status}
      state={on ? (status?.state === 'up' ? t('Ready') : t('Connecting…')) : t('Not in use')}
      switchLabel={t('Use {title}', { title })}
      question={t('Delete {title}?', { title })}
      onSwitch={() => api.switchConnection(tunnel, !on)}
      onDelete={() => api.removeConnection(tunnel)}
      {...actions}
    >
      {on && status?.state !== 'problem' && (
        <Address address={port && `127.0.0.1:${port}`} waiting={t('Connecting…')} />
      )}
    </Card>
  )
}

function stateOf({ on, status, visitors }: ServiceView): string {
  if (!on) return t('Not shared')
  if (status?.state !== 'up') return t('Connecting…')
  switch (visitors.who) {
    case 'everyone':
      return t('Open to everyone')
    case 'password':
      return t('Asks for a password')
    case 'members':
      return t('For Aperio accounts')
    case 'custom':
      return t('As imported')
  }
}

interface CardProps extends Actions {
  title: string
  about: string
  on: boolean
  status: Status | null
  /** Whether nothing is running behind it. */
  asleep?: boolean
  /** The status in a few words. */
  state: string
  switchLabel: string
  /** Asked before it is deleted. */
  question: string
  onSwitch: () => Promise<unknown>
  onDelete: () => Promise<unknown>
  children?: ReactNode
}

function Card(props: CardProps) {
  const { title, about, status, onChanged } = props
  const [deleting, setDeleting] = useState(false)
  const [refusal, setRefusal] = useState<Refusal | null>(null)

  const run = (what: Promise<unknown>) => {
    setRefusal(null)
    what.catch((e) => setRefusal(refusalOf(e))).finally(onChanged)
  }

  return (
    <article
      className="card"
      data-state={status?.state ?? 'off'}
      data-asleep={(status?.state === 'up' && props.asleep) || undefined}
    >
      <div className="top">
        <div className="name">
          <h3>{title}</h3>
          <p title={about}>{about}</p>
        </div>
        <button
          type="button"
          role="switch"
          className="switch"
          aria-checked={props.on}
          aria-label={props.switchLabel}
          onClick={() => run(props.onSwitch())}
        />
      </div>

      {props.children}
      {status?.state === 'problem' && <Problem refusal={status} />}
      <Problem refusal={refusal} />

      <div className="bottom">
        <span className="state">{props.state}</span>
        <button
          type="button"
          className="quiet"
          title={t('Edit')}
          aria-label={t('Edit')}
          onClick={props.onEdit}
        >
          <PencilIcon size={16} />
        </button>
        <button
          type="button"
          className="quiet"
          title={t('Delete')}
          aria-label={t('Delete')}
          onClick={() => setDeleting(true)}
        >
          <Trash2Icon size={16} />
        </button>
      </div>

      {deleting && (
        <Confirm
          question={props.question}
          action={t('Delete')}
          onNo={() => setDeleting(false)}
          onYes={() => run(props.onDelete())}
        />
      )}
    </article>
  )
}

function Address(props: {
  address: string | null | 0
  /** Shown until there is one. */
  waiting: string
  onOpen?: () => void
  openable?: boolean
}) {
  const { address } = props
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 1500)
    return () => clearTimeout(timer)
  }, [copied])

  if (!address) return <p className="address waiting">{props.waiting}</p>
  const [first = '', ...more] = address.split(', ')
  const copy = () => navigator.clipboard.writeText(first).then(() => setCopied(true))
  return (
    <div className="address">
      <span title={address}>
        {first}
        {more.length > 0 && ` +${more.length}`}
      </span>
      <button
        type="button"
        className="quiet"
        title={copied ? t('Copied') : t('Copy address')}
        aria-label={copied ? t('Copied') : t('Copy address')}
        onClick={copy}
      >
        {copied ? <CheckIcon size={18} /> : <CopyIcon size={18} />}
      </button>
      {props.onOpen && (
        <button
          type="button"
          className="quiet"
          title={t('Open in browser')}
          aria-label={t('Open in browser')}
          disabled={!props.openable}
          onClick={props.onOpen}
        >
          <ExternalLinkIcon size={18} />
        </button>
      )}
    </div>
  )
}

export function Confirm(props: {
  question: string
  action: string
  onYes: () => void
  onNo: () => void
}) {
  return (
    <div className="confirm" role="alertdialog" aria-label={props.question}>
      <p>{props.question}</p>
      <div>
        <button type="button" onClick={props.onNo} autoFocus>
          {t('Cancel')}
        </button>
        <button type="button" className="danger" onClick={props.onYes}>
          {props.action}
        </button>
      </div>
    </div>
  )
}

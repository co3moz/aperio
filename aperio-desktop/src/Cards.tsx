// The cards on the first screen: one for everything that is shared, and one
// for everything that is used.

import { CheckIcon, CopyIcon, ExternalLinkIcon, PencilIcon, Trash2Icon } from 'lucide-react'
import { useEffect, useState, type ReactNode } from 'react'
import {
  api,
  refusalOf,
  type ConnectionView,
  type Refusal,
  type ServiceView,
  type Status,
} from './api.ts'
import { t } from './i18n.ts'
import { Problem } from './parts.tsx'

interface Actions {
  onEdit: () => void
  onChanged: () => void
}

export function ServiceCard({ service, ...actions }: { service: ServiceView } & Actions) {
  const { source, status, hostname, on } = service
  return (
    <Card
      title={service.title}
      about={source.kind === 'port' ? `localhost:${source.port}` : source.path}
      on={on}
      status={status}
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
      {service.notice && status?.state === 'up' && (
        <Problem refusal={{ reason: service.notice, message: '' }} />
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
  }
}

interface CardProps extends Actions {
  title: string
  about: string
  on: boolean
  status: Status | null
  /** The status in a few words. */
  state: string
  switchLabel: string
  /** Asked before it is deleted. */
  question: string
  onSwitch: () => Promise<unknown>
  onDelete: () => Promise<unknown>
  children: ReactNode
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
    <article className="card" data-state={status?.state ?? 'off'}>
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
  const copy = () => navigator.clipboard.writeText(address).then(() => setCopied(true))
  return (
    <div className="address">
      <span title={address}>{address}</span>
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

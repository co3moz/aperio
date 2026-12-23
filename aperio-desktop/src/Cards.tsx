// The cards on the first screen: one for every website, one for everything
// other computers may connect to, and one for everything that is used.

import {
  ActivityIcon,
  CheckIcon,
  CopyIcon,
  ExternalLinkIcon,
  PencilIcon,
  Trash2Icon,
} from 'lucide-react'
import { motion } from 'motion/react'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { groupsOf } from './advanced.ts'
import {
  refusalOf,
  useAccount,
  type ConnectionView,
  type Kind,
  type OfferView,
  type Refusal,
  type ServiceView,
  type Source,
  type Status,
} from './api.ts'
import { copyText } from './copy.ts'
import { t } from './i18n.ts'
import { BOUNCE, Press, Reveal, Sheet, Sparks, Swap, Ticker } from './moves.tsx'
import { Caution, Confirm, Problem, Switch } from './parts.tsx'
import { Requests } from './Requests.tsx'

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
  const account = useAccount()
  const groups = groupsOf(service.settings ?? {}).map((group) => t(group))
  return (
    <Card
      kind="service"
      id={service.id}
      title={service.title}
      about={whereIs(source)}
      tags={groups}
      on={on}
      status={status}
      asleep={service.asleep}
      state={stateOf(service)}
      switchLabel={t('Share {title}', { title: service.title })}
      question={t('Delete {title}? Its address may go to someone else.', {
        title: service.title,
      })}
      more={<Requests service={service.id} />}
      {...actions}
    >
      <Reveal open={on && status?.state !== 'problem'}>
        <Address
          address={hostname}
          waiting={t('Getting an address…')}
          onOpen={() => account.openService(service.id)}
          openable={status?.state === 'up'}
        />
      </Reveal>
      <Caution show={service.asleep && status?.state !== 'problem'}>
        {t('Nothing is running there, so visitors get an error. Start your program.')}
      </Caution>
      <Problem
        refusal={
          service.notice && status?.state === 'up' ? { reason: service.notice, message: '' } : null
        }
      />
    </Card>
  )
}

export function OfferCard({ offer, ...actions }: { offer: OfferView } & Actions) {
  const { id, title, target, protocol, status, on, port } = offer
  const up = status?.state === 'up'
  const shared = port?.state === 'open' ? t('Open to everyone') : t('For computers on this server')
  return (
    <Card
      kind="offer"
      id={id}
      title={title}
      about={target}
      tags={protocol === 'tcp' ? [] : [protocol.toUpperCase()]}
      on={on}
      status={status}
      asleep={offer.asleep}
      state={on ? (up ? shared : t('Connecting…')) : t('Not shared')}
      switchLabel={t('Share {title}', { title })}
      question={t('Delete {title}? The others cannot connect to it any more.', { title })}
      {...actions}
    >
      <Reveal open={up && port !== null && port.state !== 'refused'}>
        <Address
          address={port?.state === 'open' ? `${port.host}:${port.port}` : null}
          waiting={t('Opening a port on the server…')}
        />
      </Reveal>
      <Problem refusal={up && port?.state === 'refused' ? port : null} />
      <Caution show={offer.asleep && status?.state !== 'problem'}>
        {t('Nothing is running there, so nobody can connect. Start your program.')}
      </Caution>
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
      kind="connection"
      id={tunnel}
      title={title}
      about={tunnel.replace(/^master@/, '')}
      on={on}
      status={status}
      state={on ? (status?.state === 'up' ? t('Ready') : t('Connecting…')) : t('Not in use')}
      switchLabel={t('Use {title}', { title })}
      question={t('Delete {title}?', { title })}
      {...actions}
    >
      <Reveal open={on && status?.state !== 'problem'}>
        <Address address={port ? `127.0.0.1:${port}` : null} waiting={t('Connecting…')} />
      </Reveal>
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
  kind: Kind
  id: string
  title: string
  about: string
  /** What there is to it beyond that, in a word each. */
  tags?: string[]
  on: boolean
  status: Status | null
  /** Whether nothing is running behind it. */
  asleep?: boolean
  /** The status in a few words. */
  state: string
  switchLabel: string
  /** Asked before it is deleted. */
  question: string
  /** What can be opened under it. */
  more?: ReactNode
  children?: ReactNode
}

function Card(props: CardProps) {
  const { kind, id, title, about, status, onChanged } = props
  const account = useAccount()
  const [deleting, setDeleting] = useState(false)
  const [open, setOpen] = useState(false)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const sparks = useCameUp(status)

  const run = (what: Promise<unknown>) => {
    setRefusal(null)
    return what.catch((e) => setRefusal(refusalOf(e))).finally(onChanged)
  }

  return (
    <article
      className="card"
      data-state={status?.state ?? 'off'}
      data-asleep={(status?.state === 'up' && props.asleep) || undefined}
    >
      <Sparks show={sparks} />
      <div className="top">
        <div className="name">
          <h3>{title}</h3>
          <p title={about}>{about}</p>
        </div>
        <Switch
          label={props.switchLabel}
          on={props.on}
          onChange={(on) => run(account.switch(kind, id, on))}
        />
      </div>

      {props.tags && props.tags.length > 0 && (
        <div className="tags">
          {props.tags.map((tag) => (
            <span key={tag}>{tag}</span>
          ))}
        </div>
      )}
      {props.children}
      <Problem refusal={status?.state === 'problem' ? status : null} />
      <Problem refusal={refusal} />

      <div className="bottom">
        <span className="state">
          <i className="dot" />
          <Ticker text={props.state} />
        </span>
        {props.more && (
          <Press
            className="quiet"
            title={t('Last requests')}
            aria-label={t('Last requests')}
            aria-expanded={open}
            onClick={() => setOpen(!open)}
          >
            <ActivityIcon size={16} />
          </Press>
        )}
        <Press className="quiet" title={t('Edit')} aria-label={t('Edit')} onClick={props.onEdit}>
          <PencilIcon size={16} />
        </Press>
        <Press
          className="quiet"
          title={t('Delete')}
          aria-label={t('Delete')}
          onClick={() => setDeleting(true)}
        >
          <Trash2Icon size={16} />
        </Press>
      </div>

      <Reveal open={open}>{props.more}</Reveal>

      <Sheet open={deleting} onClose={() => setDeleting(false)}>
        <Confirm
          question={props.question}
          action={t('Delete')}
          onNo={() => setDeleting(false)}
          onYes={() => {
            setDeleting(false)
            void run(account.remove(kind, id))
          }}
        />
      </Sheet>
    </article>
  )
}

/** True for a moment after something came up while somebody was looking. */
function useCameUp(status: Status | null): boolean {
  const [now, setNow] = useState(false)
  const before = useRef(status?.state)
  useEffect(() => {
    const came = before.current !== 'up' && status?.state === 'up' && before.current !== undefined
    before.current = status?.state
    if (!came) return
    setNow(true)
    const timer = setTimeout(() => setNow(false), 950)
    return () => clearTimeout(timer)
  }, [status?.state])
  return now
}

function Address(props: {
  address: string | null
  /** Shown until there is one. */
  waiting: string
  onOpen?: () => Promise<unknown>
  openable?: boolean
}) {
  const { address } = props
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 1500)
    return () => clearTimeout(timer)
  }, [copied])

  if (!address) return <p className="address waiting shimmer">{props.waiting}</p>
  const [first = '', ...more] = address.split(', ')
  const copy = () => copyText(first).then(() => setCopied(true))
  return (
    <motion.div
      className="address"
      data-copied={copied || undefined}
      initial={{ opacity: 0, scale: 0.94 }}
      animate={{ opacity: 1, scale: 1 }}
      transition={BOUNCE}
    >
      <span title={address}>
        {first}
        {more.length > 0 && ` +${more.length}`}
      </span>
      <Press
        className="quiet"
        title={copied ? t('Copied') : t('Copy address')}
        aria-label={copied ? t('Copied') : t('Copy address')}
        onClick={copy}
      >
        <Swap name={copied ? 'done' : 'copy'}>
          {copied ? <CheckIcon size={18} /> : <CopyIcon size={18} />}
        </Swap>
      </Press>
      {props.onOpen && (
        <Press
          className="quiet"
          title={t('Open in browser')}
          aria-label={t('Open in browser')}
          disabled={!props.openable}
          onClick={() => void props.onOpen?.().catch(console.error)}
        >
          <ExternalLinkIcon size={18} />
        </Press>
      )}
    </motion.div>
  )
}

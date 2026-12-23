import {
  AppWindowIcon,
  CheckIcon,
  CopyIcon,
  ExternalLinkIcon,
  FolderIcon,
  LogOutIcon,
  PencilIcon,
  Trash2Icon,
} from 'lucide-react'
import { useEffect, useState } from 'react'
import { api, refusalOf, type Refusal, type ServiceView } from './api.ts'
import { t } from './i18n.ts'
import { Choice, Logo, Problem } from './parts.tsx'

interface HomeProps {
  server: string
  services: ServiceView[]
  onAddProgram: () => void
  onAddFolder: () => void
  onEdit: (service: ServiceView) => void
  onChanged: () => void
}

export function Home(props: HomeProps) {
  const { server, services, onEdit, onChanged } = props
  const [leaving, setLeaving] = useState(false)
  const host = server.replace(/^https?:\/\//, '')
  return (
    <main className="home">
      <header>
        <Logo size={30} />
        <span className="server" title={server}>
          {host}
        </span>
        <button
          type="button"
          className="quiet"
          title={t('Leave this server')}
          aria-label={t('Leave this server')}
          onClick={() => setLeaving(true)}
        >
          <LogOutIcon size={18} />
        </button>
      </header>

      {leaving && (
        <Confirm
          question={t(
            'Leave {server}? Everything stops being shared, and you need the token to come back.',
            { server: host },
          )}
          action={t('Leave')}
          onNo={() => setLeaving(false)}
          onYes={() => api.disconnect().then(onChanged)}
        />
      )}

      <ul className="services">
        {services.map((s) => (
          <li key={s.id}>
            <ServiceCard service={s} onEdit={() => onEdit(s)} onChanged={onChanged} />
          </li>
        ))}
      </ul>

      <section className="add">
        <h2>{services.length ? t('Share something else') : t('What do you want to share?')}</h2>
        <Choice
          icon={<AppWindowIcon size={26} />}
          title={t('A program')}
          hint={t('Something running on this computer, such as a website you are building')}
          onClick={props.onAddProgram}
        />
        <Choice
          icon={<FolderIcon size={26} />}
          title={t('A folder')}
          hint={t('Its files, as a website')}
          onClick={props.onAddFolder}
        />
      </section>

      {services.some((s) => s.on) && (
        <footer>{t('Closing this window does not stop sharing.')}</footer>
      )}
    </main>
  )
}

function ServiceCard({
  service,
  onEdit,
  onChanged,
}: {
  service: ServiceView
  onEdit: () => void
  onChanged: () => void
}) {
  const [deleting, setDeleting] = useState(false)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const { source, status, hostname } = service

  const run = (what: Promise<unknown>) => {
    setRefusal(null)
    what.catch((e) => setRefusal(refusalOf(e))).finally(onChanged)
  }

  return (
    <article className="card" data-state={status?.state ?? 'off'}>
      <div className="top">
        <div className="name">
          <h3>{service.title}</h3>
          <p title={source.kind === 'folder' ? source.path : undefined}>
            {source.kind === 'port' ? `localhost:${source.port}` : source.path}
          </p>
        </div>
        <button
          type="button"
          role="switch"
          className="switch"
          aria-checked={service.on}
          aria-label={t('Share {title}', { title: service.title })}
          onClick={() => run(api.switchService(service.id, !service.on))}
        />
      </div>

      {service.on && status?.state !== 'problem' && (
        <Address service={service} hostname={hostname} />
      )}
      {status?.state === 'problem' && <Problem refusal={status} />}
      {service.notice && status?.state === 'up' && (
        <Problem refusal={{ reason: service.notice, message: '' }} />
      )}
      <Problem refusal={refusal} />

      <div className="bottom">
        <span className="state">{stateOf(service)}</span>
        <button type="button" className="quiet" title={t('Edit')} aria-label={t('Edit')} onClick={onEdit}>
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
          question={t('Delete {title}? Its address may go to someone else.', {
            title: service.title,
          })}
          action={t('Delete')}
          onNo={() => setDeleting(false)}
          onYes={() => run(api.removeService(service.id))}
        />
      )}
    </article>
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

function Address({ service, hostname }: { service: ServiceView; hostname: string | null }) {
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 1500)
    return () => clearTimeout(timer)
  }, [copied])

  if (!hostname) return <p className="address waiting">{t('Getting an address…')}</p>
  const copy = () => navigator.clipboard.writeText(hostname).then(() => setCopied(true))
  return (
    <div className="address">
      <span title={hostname}>{hostname}</span>
      <button
        type="button"
        className="quiet"
        title={copied ? t('Copied') : t('Copy address')}
        aria-label={copied ? t('Copied') : t('Copy address')}
        onClick={copy}
      >
        {copied ? <CheckIcon size={18} /> : <CopyIcon size={18} />}
      </button>
      <button
        type="button"
        className="quiet"
        title={t('Open in browser')}
        aria-label={t('Open in browser')}
        disabled={service.status?.state !== 'up'}
        onClick={() => api.openService(service.id)}
      >
        <ExternalLinkIcon size={18} />
      </button>
    </div>
  )
}

function Confirm(props: { question: string; action: string; onYes: () => void; onNo: () => void }) {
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

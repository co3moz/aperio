import { ArrowLeftIcon, FolderIcon, RefreshCwIcon } from 'lucide-react'
import { useCallback, useEffect, useState, type FormEvent } from 'react'
import {
  api,
  refusalOf,
  type LocalProgram,
  type Refusal,
  type Service,
  type Source,
  type Visitors,
} from './api.ts'
import { t } from './i18n.ts'
import { Field, Problem } from './parts.tsx'

/** Something to share, and what it is called when nobody has named it. */
export interface Picked {
  source: Source
  name: string
}

interface EditorProps {
  /** What was picked already, or null to pick a program here. */
  picked: Picked | null
  /** The service being changed, or null for a new one. */
  service: Service | null
  onClose: () => void
}

/** The system's folder window; null when it was closed without a choice. */
export async function pickFolder(): Promise<Picked | null> {
  const path = await api.pickFolder()
  if (!path) return null
  const name = path.split(/[\\/]/).filter(Boolean).at(-1) ?? path
  return { source: { kind: 'folder', path }, name }
}

export function Editor({ picked: first, service, onClose }: EditorProps) {
  const [picked, setPicked] = useState(first)

  const pickAnother = () => {
    if (picked?.source.kind === 'folder') {
      pickFolder().then((other) => other && setPicked(other), console.error)
    } else {
      setPicked(null)
    }
  }

  return (
    <main className="editor">
      <button type="button" className="back" onClick={onClose}>
        <ArrowLeftIcon size={18} /> {t('Back')}
      </button>
      {picked ? (
        <Details picked={picked} service={service} onOther={pickAnother} onClose={onClose} />
      ) : (
        <PickProgram onPick={setPicked} />
      )}
    </main>
  )
}

function PickProgram({ onPick }: { onPick: (picked: Picked) => void }) {
  const [programs, setPrograms] = useState<LocalProgram[] | null>(null)
  const [port, setPort] = useState('')
  const look = useCallback(() => {
    setPrograms(null)
    api.localPrograms().then(setPrograms, () => setPrograms([]))
  }, [])
  useEffect(look, [look])

  const number = Number(port)
  const usable = Number.isInteger(number) && number > 0 && number < 65536

  return (
    <>
      <div className="title">
        <h1>{t('Which program?')}</h1>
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
      {programs?.length === 0 && (
        <p className="lead">
          {t('Nothing that can be shared is running. Start your program, then look again.')}
        </p>
      )}
      <ul className="programs">
        {programs?.map((p) => (
          <li key={p.port}>
            <button
              type="button"
              onClick={() =>
                onPick({ source: { kind: 'port', port: p.port }, name: p.title ?? p.name })
              }
            >
              <strong>{p.title ?? p.name}</strong>
              <span>
                {p.title && `${p.name} · `}
                {t('port {port}', { port: p.port })}
              </span>
            </button>
          </li>
        ))}
      </ul>
      <form
        className="other"
        onSubmit={(e) => {
          e.preventDefault()
          if (usable) onPick({ source: { kind: 'port', port: number }, name: `localhost:${number}` })
        }}
      >
        <h2>{t('It is not in the list')}</h2>
        <div className="row">
          <input
            inputMode="numeric"
            aria-label={t('Port number')}
            placeholder={t('Port number')}
            value={port}
            onChange={(e) => setPort(e.target.value.replace(/\D/g, ''))}
          />
          <button type="submit" disabled={!usable}>
            {t('Continue')}
          </button>
        </div>
      </form>
    </>
  )
}

const WHO: { who: Visitors['who']; title: string; hint: string }[] = [
  {
    who: 'members',
    title: 'People with an Aperio account',
    hint: 'They sign in to your server first',
  },
  {
    who: 'password',
    title: 'Anyone with the password',
    hint: 'You choose a user name and a password',
  },
  { who: 'everyone', title: 'Everyone', hint: 'Whoever has the address, without signing in' },
]

function Details(props: {
  picked: Picked
  service: Service | null
  onOther: () => void
  onClose: () => void
}) {
  const { service } = props
  const { source } = props.picked
  const known = service?.visitors
  const [title, setTitle] = useState(service?.title ?? props.picked.name)
  const [who, setWho] = useState<Visitors['who']>(known?.who ?? 'members')
  const [user, setUser] = useState(known?.who === 'password' ? known.user : '')
  const [password, setPassword] = useState(known?.who === 'password' ? known.password : '')
  const [hostname, setHostname] = useState(service?.hostname ?? '')
  const [busy, setBusy] = useState(false)
  const [refusal, setRefusal] = useState<Refusal | null>(null)

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    setBusy(true)
    setRefusal(null)
    try {
      await api.saveService({
        id: service?.id ?? '',
        title,
        source,
        hostname: hostname.trim() || null,
        visitors: who === 'password' ? { who, user, password } : { who },
        on: service?.on ?? true,
      })
      props.onClose()
    } catch (e) {
      setRefusal(refusalOf(e))
      setBusy(false)
    }
  }

  return (
    <form onSubmit={submit}>
      <button type="button" className="chosen" title={t('Change what is shared')} onClick={props.onOther}>
        {source.kind === 'folder' && <FolderIcon size={18} />}
        <span>{source.kind === 'port' ? `localhost:${source.port}` : source.path}</span>
      </button>

      <Field label={t('Name')}>
        <input value={title} onChange={(e) => setTitle(e.target.value)} autoFocus maxLength={60} />
      </Field>

      <fieldset>
        <legend>{t('Who can visit?')}</legend>
        {WHO.map((option) => (
          <label key={option.who} className="option">
            <input
              type="radio"
              name="who"
              checked={who === option.who}
              onChange={() => setWho(option.who)}
            />
            <span>
              <strong>{t(option.title)}</strong>
              <small>{t(option.hint)}</small>
            </span>
          </label>
        ))}
      </fieldset>

      {who === 'password' && (
        <div className="row">
          <Field label={t('User name')}>
            <input value={user} onChange={(e) => setUser(e.target.value)} autoComplete="off" />
          </Field>
          <Field label={t('Password')}>
            <input value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="off" />
          </Field>
        </div>
      )}

      {source.kind === 'folder' && (
        <p className="caution">{t('Every file in this folder can be opened, hidden ones too.')}</p>
      )}

      <Field label={t('Address')} hint={t('Leave it empty and the server gives you one')}>
        <input
          value={hostname}
          onChange={(e) => setHostname(e.target.value)}
          placeholder="photos.example.com"
          spellCheck={false}
          autoComplete="off"
        />
      </Field>

      <Problem refusal={refusal} />
      <button type="submit" className="primary" disabled={busy}>
        {service ? t('Save') : t('Share')}
      </button>
    </form>
  )
}

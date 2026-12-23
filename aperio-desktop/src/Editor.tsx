// A website of this computer: what it is, who gets in, and how it is served.

import { FolderIcon } from 'lucide-react'
import { motion } from 'motion/react'
import { useCallback, useEffect, useState, type FormEvent } from 'react'
import { Advanced, type Draft } from './Advanced.tsx'
import { getAt, setAt } from './advanced.ts'
import {
  api,
  refusalOf,
  useAccount,
  type LocalProgram,
  type Refusal,
  type Service,
  type Source,
  type Visitors,
} from './api.ts'
import { useBusy } from './busy.tsx'
import { whereIs } from './Cards.tsx'
import { t } from './i18n.ts'
import { Cascade, Press, Reveal, Screens, Step } from './moves.tsx'
import { Back, Field, LookFor, Problem, Toggle, Waiting } from './parts.tsx'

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
      <Back onClick={onClose} />
      <Screens name={picked ? 'details' : 'pick'} way={picked ? 1 : -1}>
        {picked ? (
          <Details picked={picked} service={service} onOther={pickAnother} onClose={onClose} />
        ) : (
          <PickProgram onPick={setPicked} />
        )}
      </Screens>
    </main>
  )
}

function PickProgram({ onPick }: { onPick: (picked: Picked) => void }) {
  const [programs, setPrograms] = useState<LocalProgram[] | null>(null)
  const [other, setOther] = useState('')
  const look = useCallback(() => {
    setPrograms(null)
    api.localPrograms().then(setPrograms, () => setPrograms([]))
  }, [])
  useEffect(look, [look])
  const source = sourceOf(other)

  return (
    <div className="stack">
      <LookFor title={t('Which program?')} looking={!programs} onLook={look} />
      {!programs && <Waiting />}
      {programs?.length === 0 && (
        <p className="lead">
          {t('Nothing that can be shared is running. Start your program, then look again.')}
        </p>
      )}
      {programs && (
        <Cascade className="programs">
          {programs.map((p) => (
            <Step key={p.port}>
              <Press
                onClick={() =>
                  onPick({ source: { kind: 'port', port: p.port }, name: p.title ?? p.name })
                }
              >
                <strong>{p.title ?? p.name}</strong>
                <span>
                  {p.title && `${p.name} · `}
                  {t('port {port}', { port: p.port })}
                </span>
              </Press>
            </Step>
          ))}
        </Cascade>
      )}
      <form
        className="other"
        onSubmit={(e) => {
          e.preventDefault()
          if (source) onPick({ source, name: whereIs(source) })
        }}
      >
        <h2>{t('It is not in the list')}</h2>
        <div className="row">
          <input
            aria-label={t('Port or address')}
            placeholder={t('Port or address')}
            spellCheck={false}
            value={other}
            onChange={(e) => setOther(e.target.value)}
          />
          <Press type="submit" disabled={!source}>
            {t('Continue')}
          </Press>
        </div>
        <small>{t('An address is for another device here, such as http://192.168.1.20')}</small>
      </form>
    </div>
  )
}

/** A port of this computer, or an address of something near it. */
function sourceOf(text: string): Source | null {
  const plain = text.trim().replace(/^http:\/\/localhost:(\d+)\/?$/, '$1')
  if (/^\d+$/.test(plain)) {
    const port = Number(plain)
    return port > 0 && port < 65536 ? { kind: 'port', port } : null
  }
  if (!plain || /\s/.test(plain)) return null
  return { kind: 'address', url: plain.includes('://') ? plain : `http://${plain}` }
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
  { who: 'custom', title: 'As imported', hint: 'What aperio.yaml or the server says about it' },
]

function Details(props: {
  picked: Picked
  service: Service | null
  onOther: () => void
  onClose: () => void
}) {
  const { service } = props
  const { source } = props.picked
  const account = useAccount()
  const busy = useBusy()
  const known = service?.visitors
  const [title, setTitle] = useState(service?.title ?? props.picked.name)
  const [who, setWho] = useState<Visitors['who']>(known?.who ?? 'members')
  const [user, setUser] = useState(known?.who === 'password' ? known.user : '')
  const [password, setPassword] = useState(known?.who === 'password' ? known.password : '')
  const [hostname, setHostname] = useState(service?.hostname ?? '')
  const [draft, setDraft] = useState<Draft>({ settings: service?.settings ?? {}, text: null })
  const [refusal, setRefusal] = useState<Refusal | null>(null)

  const visitors = (): Visitors => {
    if (who === 'password') return { who, user, password }
    if (who === 'custom') return known?.who === 'custom' ? known : { who, access: null }
    return { who }
  }

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    setRefusal(null)
    try {
      const { settings, text } = draft
      const service_ = {
        id: service?.id ?? '',
        title,
        source,
        hostname: hostname.trim() || null,
        visitors: visitors(),
        settings: text === null ? settings : await api.settingsFromYaml(text),
        on: service?.on ?? true,
      }
      await busy(t('Checking the settings…'), () => account.saveService(service_))
      props.onClose()
    } catch (e) {
      setRefusal(refusalOf(e))
    }
  }

  return (
    <form onSubmit={submit}>
      <Press className="chosen" title={t('Change what is shared')} onClick={props.onOther}>
        {source.kind === 'folder' && <FolderIcon size={18} />}
        <span>{whereIs(source)}</span>
      </Press>

      <Field label={t('Name')}>
        <input value={title} onChange={(e) => setTitle(e.target.value)} autoFocus maxLength={60} />
      </Field>

      <fieldset>
        <legend>{t('Who can visit?')}</legend>
        {WHO.filter((option) => option.who !== 'custom' || known?.who === 'custom').map(
          (option) => (
            <motion.label key={option.who} className="option" whileTap={{ scale: 0.98 }}>
              {who === option.who && <motion.span layoutId="who" className="chosen-one" />}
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
            </motion.label>
          ),
        )}
        <Reveal open={who === 'password'}>
          <div className="row">
            <Field label={t('User name')}>
              <input value={user} onChange={(e) => setUser(e.target.value)} autoComplete="off" />
            </Field>
            <Field label={t('Password')}>
              <input
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                autoComplete="off"
              />
            </Field>
          </div>
        </Reveal>
      </fieldset>

      {source.kind === 'folder' && <FolderOptions draft={draft} onChange={setDraft} />}

      <Field label={t('Address')} hint={t('Leave it empty and the server gives you one')}>
        <input
          value={hostname}
          onChange={(e) => setHostname(e.target.value)}
          placeholder="photos.example.com"
          spellCheck={false}
          autoComplete="off"
        />
      </Field>

      <Advanced draft={draft} onChange={setDraft} />

      <Problem refusal={refusal} />
      <Press type="submit" className="primary">
        {service ? t('Save') : t('Share')}
      </Press>
    </form>
  )
}

/** How a folder answers for what is not in it. */
function FolderOptions({ draft, onChange }: { draft: Draft; onChange: (draft: Draft) => void }) {
  const { settings } = draft
  // As text it is edited there, and here it would be written over.
  if (draft.text !== null) return null
  const set = (key: string, value: unknown) =>
    onChange({ settings: setAt(settings, key, value), text: null })
  return (
    <div className="folder">
      <p className="caution">{t('Every file in this folder can be opened, hidden ones too.')}</p>
      <Toggle
        label={t('It is a single-page app')}
        hint={t('Every address in it opens index.html, as React, Vue and the like expect')}
        on={getAt(settings, 'serve_spa') === true}
        onChange={(on) => set('serve_spa', on || undefined)}
      />
      <Field
        label={t('Page for what is not found')}
        hint={t('A file of this folder. Without one the browser shows its own')}
      >
        <input
          placeholder="404.html"
          spellCheck={false}
          value={String(getAt(settings, 'serve_404') ?? '')}
          onChange={(e) => set('serve_404', e.target.value.trim() || undefined)}
        />
      </Field>
    </div>
  )
}

// Letting others connect to something here: which program, and how.

import { useCallback, useEffect, useState, type FormEvent } from 'react'
import {
  api,
  refusalOf,
  useAccount,
  type LocalServer,
  type Offer,
  type Protocol,
  type Public,
  type Refusal,
} from './api.ts'
import { useBusy } from './busy.tsx'
import { t } from './i18n.ts'
import { Cascade, Press, Reveal, Screens, Step } from './moves.tsx'
import { Back, Caution, Field, LookFor, Problem, Segments, Toggle, Waiting } from './parts.tsx'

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
      <Back onClick={onClose} />
      <Screens name={picked ? 'details' : 'pick'} way={1}>
        {picked ? (
          <Details offer={picked} isNew={!offer} onClose={onClose} />
        ) : (
          <PickServer onPick={pick} />
        )}
      </Screens>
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
    <div className="stack">
      <LookFor title={t('Connect to what?')} looking={!servers} onLook={look} />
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
          <Press type="submit" disabled={!/:\d+$/.test(target)}>
            {t('Continue')}
          </Press>
        </div>
      </form>
      {!servers && <Waiting rows={5} />}
      {servers?.length === 0 && (
        <p className="lead">
          {t('Nothing that can be shared is running. Start your program, then look again.')}
        </p>
      )}
      {servers && (
        <Cascade className="programs">
          {servers.map((s) => (
            <Step key={s.port}>
              <Press
                onClick={() => props.onPick(s.known ?? s.name, `localhost:${s.port}`, s.protocol)}
              >
                <strong>{s.known ?? s.name}</strong>
                <span>
                  {s.known && s.known.toLowerCase() !== s.name.toLowerCase() && `${s.name} · `}
                  {t('port {port}', { port: s.port })}
                </span>
              </Press>
            </Step>
          ))}
        </Cascade>
      )}
    </div>
  )
}

const PROTOCOLS: Protocol[] = ['tcp', 'udp', 'tcp/udp']

function Details(props: { offer: Offer; isNew: boolean; onClose: () => void }) {
  const account = useAccount()
  const busy = useBusy()
  const [offer, setOffer] = useState(props.offer)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const put = (part: Partial<Offer>) => setOffer({ ...offer, ...part })
  const open = offer.public ?? null
  const putPublic = (part: Partial<Public>) =>
    put({ public: { port: null, host: null, ...open, ...part } })

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    setRefusal(null)
    try {
      await busy(t('Checking the settings…'), () => account.saveOffer(offer))
      props.onClose()
    } catch (e) {
      setRefusal(refusalOf(e))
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
      <Field label={t('Where it is')}>
        <input
          value={offer.target}
          spellCheck={false}
          onChange={(e) => put({ target: e.target.value })}
        />
      </Field>
      <div className="field">
        <span>{t('Kind')}</span>
        <Segments
          name="protocol"
          value={offer.protocol}
          options={PROTOCOLS.map((value) => ({ value, label: value.toUpperCase() }))}
          onChange={(protocol) => put({ protocol })}
        />
        <small>{t('Most programs use TCP, and some games UDP')}</small>
      </div>

      <section className="box">
        <Toggle
          label={t('Open to people without Aperio')}
          hint={t('A port of the server leads here, for a game your friends join')}
          on={open !== null}
          // Nobody outside could read it.
          onChange={(on) => put(on ? { public: { port: null, host: null }, encrypted: false } : { public: null })}
        />
        <Reveal open={open !== null}>
          <div className="stack">
            <div className="row">
              <Field label={t('Port on the server')}>
                <input
                  inputMode="numeric"
                  placeholder={t('Any')}
                  value={open?.port ?? ''}
                  onChange={(e) => {
                    const port = Number(e.target.value.replace(/\D/g, ''))
                    putPublic({ port: port > 0 && port < 65536 ? port : null })
                  }}
                />
              </Field>
              <Field label={t('Address people use')}>
                <input
                  placeholder={t('The server’s')}
                  spellCheck={false}
                  value={open?.host ?? ''}
                  onChange={(e) => putPublic({ host: e.target.value || null })}
                />
              </Field>
            </div>
            <small>
              {t(
                'The port has to be open in the firewall of the server too. If the server is behind Cloudflare or another CDN, enter its real address: they pass on websites only.',
              )}
            </small>
          </div>
        </Reveal>
      </section>

      <Reveal open={offer.protocol === 'tcp' && open === null}>
        <section className="box">
          <Toggle
            label={t('Encrypt it so that the server cannot read it')}
            on={offer.encrypted}
            onChange={(encrypted) => put({ encrypted })}
          />
          <Reveal open={offer.encrypted}>
            <Field label={t('Secret')} hint={t('Optional. The others need the same one')}>
              <input
                value={offer.secret ?? ''}
                onChange={(e) => put({ secret: e.target.value })}
                autoComplete="off"
              />
            </Field>
          </Reveal>
        </section>
      </Reveal>

      <Caution show={open !== null}>
        {t('Anybody who finds the port can connect. Only share what asks for a password itself, or does no harm.')}
      </Caution>
      <p className="lead">
        {t(
          'Computers on this server can connect to it when their token allows it. In their Aperio it is under "A shared connection".',
        )}
      </p>
      <Problem refusal={refusal} />
      <Press type="submit" className="primary">
        {props.isNew ? t('Share') : t('Save')}
      </Press>
    </form>
  )
}

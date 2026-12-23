// Using what another computer shares: which one, and where it is to be reached
// on this computer.

import { useCallback, useEffect, useState, type FormEvent } from 'react'
import {
  refusalOf,
  useAccount,
  type Connection,
  type Refusal,
  type Tunnel,
} from './api.ts'
import { useBusy } from './busy.tsx'
import { t } from './i18n.ts'
import { Cascade, Press, Screens, Step } from './moves.tsx'
import { Back, Field, LookFor, Problem, Waiting } from './parts.tsx'

interface UseProps {
  /** The connection being changed, or null to pick a new one. */
  connection: Connection | null
  /** The tunnels that are used already. */
  used: string[]
  /** What this computer offers itself, by id. */
  own: string[]
  onClose: () => void
}

/** A tunnel's name as a person wrote it: the organization only when it is not
 *  the server's own. */
const shortName = (name: string) => name.replace(/^master@/, '')

export function Use({ connection, used, own, onClose }: UseProps) {
  const [picked, setPicked] = useState(connection)
  return (
    <main className="editor">
      <Back onClick={onClose} />
      <Screens name={picked ? 'details' : 'pick'} way={1}>
        {picked ? (
          <Details picked={picked} isNew={!connection} onClose={onClose} />
        ) : (
          <Pick
            used={used}
            own={own}
            onPick={(tunnel) =>
              setPicked({
                tunnel: tunnel.name,
                title: tunnel.custom_name ?? shortName(tunnel.name),
                port: null,
                encrypted: tunnel.encrypt,
                secret: null,
                on: true,
              })
            }
          />
        )}
      </Screens>
    </main>
  )
}

function Pick(props: { used: string[]; own: string[]; onPick: (tunnel: Tunnel) => void }) {
  const { used, onPick } = props
  const account = useAccount()
  const [tunnels, setTunnels] = useState<Tunnel[] | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const look = useCallback(() => {
    setTunnels(null)
    setRefusal(null)
    account.sharedByOthers().then(setTunnels, (e) => {
      setTunnels([])
      setRefusal(refusalOf(e))
    })
  }, [account])
  useEffect(look, [look])
  const offered = tunnels?.filter((one) => !props.own.includes(one.name.replace(/^.*@/, '')))

  const about = (tunnel: Tunnel) => {
    if (used.includes(tunnel.name)) return t('in use')
    if (!tunnel.available) return t('offline')
    return tunnel.client_name ?? (tunnel.custom_name ? shortName(tunnel.name) : '')
  }

  return (
    <div className="stack">
      <LookFor title={t('Which connection?')} looking={!tunnels} onLook={look} />
      <Problem refusal={refusal} />
      {!offered && <Waiting />}
      {offered?.length === 0 && !refusal && (
        <p className="lead">
          {t(
            'There is nothing to use. Either no computer is sharing a connection right now, or your token may not use them. Whoever runs the server can allow it.',
          )}
        </p>
      )}
      {offered && (
        <Cascade className="programs">
          {offered.map((tunnel) => (
            <Step key={tunnel.name}>
              <Press disabled={used.includes(tunnel.name)} onClick={() => onPick(tunnel)}>
                <strong>{tunnel.custom_name ?? shortName(tunnel.name)}</strong>
                <span>{about(tunnel)}</span>
              </Press>
            </Step>
          ))}
        </Cascade>
      )}
    </div>
  )
}

function Details(props: { picked: Connection; isNew: boolean; onClose: () => void }) {
  const { picked } = props
  const account = useAccount()
  const busy = useBusy()
  const [title, setTitle] = useState(picked.title)
  const [port, setPort] = useState(picked.port?.toString() ?? '')
  const [secret, setSecret] = useState(picked.secret ?? '')
  const [refusal, setRefusal] = useState<Refusal | null>(null)

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (Number(port) > 65535) {
      setRefusal({ reason: 'port_unusable', message: '' })
      return
    }
    setRefusal(null)
    try {
      const connection = { ...picked, title, port: Number(port) || null, secret }
      await busy(t('Checking the settings…'), () => account.saveConnection(connection))
      props.onClose()
    } catch (e) {
      setRefusal(refusalOf(e))
    }
  }

  return (
    <form onSubmit={submit}>
      <Field label={t('Name')}>
        <input value={title} onChange={(e) => setTitle(e.target.value)} autoFocus maxLength={60} />
      </Field>
      <Field
        label={t('Port on this computer')}
        hint={t('Your programs connect to it here. Leave it empty and a free one is chosen')}
      >
        <input
          inputMode="numeric"
          value={port}
          onChange={(e) => setPort(e.target.value.replace(/\D/g, ''))}
          autoComplete="off"
        />
      </Field>
      {picked.encrypted && (
        <Field label={t('Secret')} hint={t('Only if whoever shares it gave you one')}>
          <input value={secret} onChange={(e) => setSecret(e.target.value)} autoComplete="off" />
        </Field>
      )}
      <Problem refusal={refusal} />
      <Press type="submit" className="primary">
        {props.isNew ? t('Use') : t('Save')}
      </Press>
    </form>
  )
}

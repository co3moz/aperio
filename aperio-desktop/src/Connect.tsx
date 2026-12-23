import { useState, type FormEvent } from 'react'
import { api, refusalOf, type Refusal } from './api.ts'
import { t } from './i18n.ts'
import { Field, Logo, Problem } from './parts.tsx'

export function Connect({ onConnected }: { onConnected: () => void }) {
  const [url, setUrl] = useState('')
  const [token, setToken] = useState('')
  const [busy, setBusy] = useState(false)
  const [refusal, setRefusal] = useState<Refusal | null>(null)

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    setBusy(true)
    setRefusal(null)
    try {
      await api.connect(url, token)
      onConnected()
    } catch (e) {
      setRefusal(refusalOf(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="connect">
      <div className="mark">
        <Logo size={72} />
      </div>
      <h1>{t('Connect to your server')}</h1>
      <p className="lead">{t('Share what runs on this computer, and use what others share.')}</p>
      <form onSubmit={submit}>
        <Field label={t('Server address')}>
          <input
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder="aperio.example.com"
            autoFocus
            spellCheck={false}
            autoComplete="off"
          />
        </Field>
        <Field label={t('Token')} hint={t('Whoever runs the server gives you both.')}>
          <input
            type="password"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            spellCheck={false}
            autoComplete="off"
          />
        </Field>
        <Problem refusal={refusal} />
        <button type="submit" className="primary" disabled={busy}>
          {busy ? t('Connecting…') : t('Connect')}
        </button>
      </form>
    </main>
  )
}

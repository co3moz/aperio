// Signing in to a server, or changing how one is signed in to.

import { LanguagesIcon } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { api, hostOf, refusalOf, type Account, type Refusal } from './api.ts'
import { useBusy } from './busy.tsx'
import { t } from './i18n.ts'
import { DrawnLogo } from './Logo.tsx'
import { Accordion, Cascade, Press, Step } from './moves.tsx'
import { Back, Field, LanguageSelect, Problem } from './parts.tsx'

interface ServerFormProps {
  /** The one being changed, or null for a new one. */
  account: Account | null
  /** null when there is no other screen to go back to. */
  onBack: (() => void) | null
  language: string | null
  onLanguage: () => void
  onDone: (account: string) => void
}

export function ServerForm(props: ServerFormProps) {
  const { account, onBack, onDone } = props
  const [url, setUrl] = useState(account ? hostOf(account.url) : '')
  const [token, setToken] = useState('')
  const [proxy, setProxy] = useState(account?.proxy ?? '')
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const busy = useBusy()

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    setRefusal(null)
    try {
      // The address of one that is known is what it is known by.
      const address = account?.url ?? url
      onDone(await busy(t('Connecting…'), () => api.connect(address, token, proxy)))
    } catch (e) {
      setRefusal(refusalOf(e))
    }
  }

  return (
    <main className="connect">
      {onBack && <Back onClick={onBack} />}
      <Cascade className="middle">
        <Step className="mark">
          <DrawnLogo size={84} />
        </Step>
        <Step>
          <h1>{account ? hostOf(account.url) : t('Connect to your server')}</h1>
          {!account && (
            <p className="lead">
              {t('Share what runs on this computer, and use what others share.')}
            </p>
          )}
        </Step>
        <Step>
          <form onSubmit={submit}>
            {!account && (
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
            )}
            <Field
              label={t('Token')}
              hint={
                account
                  ? t('Leave it empty to keep the one there is')
                  : t('Whoever runs the server gives you both.')
              }
            >
              <input
                type="password"
                value={token}
                onChange={(e) => setToken(e.target.value)}
                spellCheck={false}
                autoComplete="off"
              />
            </Field>
            <Accordion title={t('Through a proxy')} open={proxy !== ''}>
              <Field
                label={t('Address of the proxy')}
                hint={t('Only for a network that has no other way out, as in some offices')}
              >
                <input
                  value={proxy}
                  onChange={(e) => setProxy(e.target.value)}
                  placeholder="proxy.example.com:3128"
                  spellCheck={false}
                  autoComplete="off"
                />
              </Field>
            </Accordion>
            <Problem refusal={refusal} />
            <Press type="submit" className="primary">
              {account ? t('Save') : t('Connect')}
            </Press>
            {!account && (
              <small className="aside">
                {t('Or make a token on the dashboard and press "Open in Aperio Desktop" there.')}
              </small>
            )}
          </form>
        </Step>
        {/* The preferences have it too, and there is no way to them yet. */}
        {!onBack && (
          <Step className="speaks">
            <LanguagesIcon size={16} aria-hidden="true" />
            <LanguageSelect
              chosen={props.language}
              onChoose={(language) => {
                api.setLanguage(language).then(props.onLanguage, (e) => setRefusal(refusalOf(e)))
              }}
            />
          </Step>
        )}
      </Cascade>
    </main>
  )
}

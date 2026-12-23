// What is about the app and its servers rather than about something shared.

import { useCallback, useEffect, useState } from 'react'
import { api, hostOf, refusalOf, type About, type Account, type Refusal } from './api.ts'
import { useBusy } from './busy.tsx'
import { copyText } from './copy.ts'
import { t } from './i18n.ts'
import { Cascade, Press, Reveal, Sheet, Step } from './moves.tsx'
import { Back, Confirm, Field, LanguageSelect, Problem, Toggle } from './parts.tsx'

interface PreferencesProps {
  accounts: Account[]
  notifications: boolean
  language: string | null
  onEditAccount: (account: Account) => void
  onChanged: () => void
  onClose: () => void
}

export function Preferences(props: PreferencesProps) {
  const [about, setAbout] = useState<About | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const [leaving, setLeaving] = useState<Account | null>(null)
  const busy = useBusy()
  const refresh = useCallback(() => api.about().then(setAbout, console.error), [])
  useEffect(() => void refresh(), [refresh])
  const run = (what: Promise<unknown>) => {
    setRefusal(null)
    return what.catch((e) => setRefusal(refusalOf(e)))
  }
  const leave = (account: Account) => {
    setLeaving(null)
    void run(busy(t('Signing out…'), () => api.leave(account.id)).then(props.onChanged))
  }

  return (
    <main className="editor">
      <Back onClick={props.onClose} />
      <Cascade className="stack">
        <Step className="box">
          <Toggle
            label={t('Start with the computer')}
            hint={t('Without the window. What is on is shared from then on')}
            on={about?.autostart ?? false}
            onChange={(on) => run(api.setAutostart(on)).then(refresh)}
          />
          <Toggle
            label={t('Tell me when something stops working')}
            hint={t('As a notification, when this window is not in front')}
            on={props.notifications}
            onChange={(on) => run(api.setNotifications(on)).then(props.onChanged)}
          />
          <Field label={t('Language')}>
            <LanguageSelect
              chosen={props.language}
              onChoose={(language) => void run(api.setLanguage(language)).then(props.onChanged)}
            />
          </Field>
          <Problem refusal={refusal} />
        </Step>

        <Step className="part">
          <h2>{t('Your servers')}</h2>
          {props.accounts.map((account) => (
            <div className="row spread" key={account.id}>
              <span className="host">{hostOf(account.url)}</span>
              <Press onClick={() => props.onEditAccount(account)}>{t('Edit')}</Press>
              <Press onClick={() => setLeaving(account)}>{t('Sign out')}</Press>
            </div>
          ))}
        </Step>

        <Step>
          <Log onProblem={setRefusal} />
        </Step>
        {about && <footer>{t('Aperio {version}', { version: about.version })}</footer>}
      </Cascade>
      <Sheet open={leaving !== null} onClose={() => setLeaving(null)}>
        {leaving && (
          <Confirm
            question={t(
              'Sign out of {server}? Everything set up for it is deleted, and you need the token to come back.',
              { server: hostOf(leaving.url) },
            )}
            action={t('Sign out')}
            onNo={() => setLeaving(null)}
            onYes={() => leave(leaving)}
          />
        )}
      </Sheet>
    </main>
  )
}

function Log({ onProblem }: { onProblem: (refusal: Refusal) => void }) {
  const [text, setText] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)
  const read = () => {
    setCopied(false)
    api.log().then(setText, console.error)
  }
  // The end is what somebody is looking for.
  const toEnd = useCallback((box: HTMLPreElement | null) => {
    if (box) box.scrollTop = box.scrollHeight
  }, [])

  return (
    <section className="part">
      <h2>{t('Log')}</h2>
      <small>
        {t('What happened, for whoever helps you when something does not work. It has addresses in it, and no passwords')}
      </small>
      <Reveal open={text !== null}>
        <pre key={text} ref={toEnd}>
          {text || t('Nothing yet')}
        </pre>
      </Reveal>
      <div className="row">
        <Press onClick={read}>{text === null ? t('Show') : t('Look again')}</Press>
        {text && (
          <Press onClick={() => void copyText(text).then(() => setCopied(true))}>
            {copied ? t('Copied') : t('Copy')}
          </Press>
        )}
        <Press onClick={() => void api.showLog().catch((e) => onProblem(refusalOf(e)))}>
          {t('Show the file')}
        </Press>
      </div>
    </section>
  )
}

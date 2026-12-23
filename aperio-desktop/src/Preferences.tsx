// What is about the app rather than about something it shares.

import { ArrowLeftIcon } from 'lucide-react'
import { useCallback, useEffect, useState } from 'react'
import { api, refusalOf, type About, type Refusal } from './api.ts'
import { Confirm } from './Cards.tsx'
import { t } from './i18n.ts'
import { Problem, Toggle } from './parts.tsx'

export function Preferences({ server, onClose }: { server: string; onClose: () => void }) {
  const [about, setAbout] = useState<About | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const [leaving, setLeaving] = useState(false)
  const refresh = useCallback(() => {
    api.about().then(setAbout, console.error)
  }, [])
  useEffect(refresh, [refresh])
  const run = (what: Promise<unknown>) => {
    setRefusal(null)
    what.catch((e) => setRefusal(refusalOf(e))).finally(refresh)
  }

  return (
    <main className="editor">
      <button type="button" className="back" onClick={onClose}>
        <ArrowLeftIcon size={18} /> {t('Back')}
      </button>
      <Toggle
        label={t('Start with the computer')}
        hint={t('Without the window. What is on is shared from then on')}
        on={about?.autostart ?? false}
        onChange={(on) => run(api.setAutostart(on))}
      />
      <Problem refusal={refusal} />

      <section className="part">
        <h2>{t('Server')}</h2>
        <div className="row spread">
          <span className="server">{server.replace(/^https?:\/\//, '')}</span>
          <button type="button" onClick={() => setLeaving(true)}>
            {t('Leave')}
          </button>
        </div>
        {leaving && (
          <Confirm
            question={t(
              'Leave {server}? Everything here is switched off, and you need the token to come back.',
              { server: server.replace(/^https?:\/\//, '') },
            )}
            action={t('Leave')}
            onNo={() => setLeaving(false)}
            onYes={() => run(api.disconnect().then(onClose))}
          />
        )}
      </section>

      <Log onProblem={setRefusal} />
      {about && <footer>{t('Aperio {version}', { version: about.version })}</footer>}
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
      {text !== null && (
        <pre key={text} ref={toEnd}>
          {text || t('Nothing yet')}
        </pre>
      )}
      <div className="row">
        <button type="button" onClick={read}>
          {text === null ? t('Show') : t('Look again')}
        </button>
        {text && (
          <button
            type="button"
            onClick={() => navigator.clipboard.writeText(text).then(() => setCopied(true))}
          >
            {copied ? t('Copied') : t('Copy')}
          </button>
        )}
        <button type="button" onClick={() => api.showLog().catch((e) => onProblem(refusalOf(e)))}>
          {t('Show the file')}
        </button>
      </div>
    </section>
  )
}

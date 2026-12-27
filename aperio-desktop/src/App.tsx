import { MotionConfig } from 'motion/react'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  accountApi,
  api,
  CurrentAccount,
  hostOf,
  refusalOf,
  type Account,
  type ConnectionView,
  type Link,
  type OfferView,
  type Refusal,
  type ServiceView,
  type View,
} from './api.ts'
import { BusyScreen, useBusy } from './busy.tsx'
import { Editor, pickFolder, type Picked } from './Editor.tsx'
import { Home } from './Home.tsx'
import { speak, t } from './i18n.ts'
import { Orbit, Press, Screens, Sheet } from './moves.tsx'
import { news, type Memory, type News } from './notify.ts'
import { OfferEditor } from './Offer.tsx'
import { Problem } from './parts.tsx'
import { Preferences } from './Preferences.tsx'
import { ServerForm } from './ServerForm.tsx'
import { findUpdate } from './update.ts'
import { Use } from './Use.tsx'

/** Time between two looks for another release. */
const UPDATE_EVERY = 12 * 60 * 60 * 1000

/** What is open over the first screen: something shared or something used,
 *  that is there or new, a server, or the preferences. */
type Open =
  | { what: 'service'; service: ServiceView | null; picked: Picked | null }
  | { what: 'offer'; offer: OfferView | null }
  | { what: 'connection'; connection: ConnectionView | null }
  | { what: 'preferences' }
  | { what: 'server'; account: Account | null; from: Open | null }

export function App() {
  return (
    <MotionConfig reducedMotion="user">
      <div className="aurora" aria-hidden="true" />
      <BusyScreen>
        <Window />
      </BusyScreen>
    </MotionConfig>
  )
}

function Window() {
  const [view, setView] = useState<View | null>(null)
  const [chosen, setChosen] = useState<string | null>(null)
  const [open, setOpen] = useState<Open | null>(null)

  const refresh = useCallback(() => {
    api.view().then((view) => {
      // First, so that everything is drawn in it.
      speak(view.language)
      setView(view)
    }, console.error)
  }, [])

  useEffect(() => {
    refresh()
    const listening = api.onChange(refresh)
    return () => {
      listening.then((stop) => stop(), console.error)
    }
  }, [refresh])
  const language = view?.language
  useEffect(() => {
    if (language === undefined) return
    api.nameTray(t('Open Aperio'), t('Quit')).catch(console.error)
  }, [language])
  useNews(view)

  const account = view?.accounts.find((a) => a.id === chosen) ?? view?.accounts[0]
  const update = useUpdate(account?.id)
  const id = account?.id ?? ''
  const current = useMemo(() => accountApi(id), [id])

  if (!view) {
    return (
      <div className="starting">
        <Orbit size={64} />
      </div>
    )
  }

  const close = () => {
    setOpen(null)
    refresh()
  }
  const goTo = (account: string) => {
    setChosen(account)
    close()
  }
  const speaking = { language: view.language, onLanguage: refresh }
  const [name, screen] = (() => {
    if (!account) {
      return ['connect', <ServerForm key="new" account={null} onBack={null} {...speaking} onDone={goTo} />]
    }
    switch (open?.what) {
      case 'service':
        return ['service', <Editor service={open.service} picked={open.picked} onClose={close} />]
      case 'offer':
        return ['offer', <OfferEditor offer={open.offer} onClose={close} />]
      case 'connection':
        return [
          'connection',
          <Use
            connection={open.connection}
            used={account.connections.map((c) => c.tunnel)}
            own={account.offers.map((o) => o.id)}
            onClose={close}
          />,
        ]
      case 'server':
        return [
          'server',
          <ServerForm
            account={open.account}
            onBack={() => setOpen(open.from)}
            {...speaking}
            onDone={goTo}
          />,
        ]
      case 'preferences':
        return [
          'preferences',
          <Preferences
            accounts={view.accounts}
            notifications={view.notifications}
            language={view.language}
            onEditAccount={(a) => setOpen({ what: 'server', account: a, from: open })}
            onChanged={refresh}
            onClose={close}
          />,
        ]
      default:
        return [
          `home ${account.id}`,
          <Home
            account={account}
            accounts={view.accounts}
            update={update}
            onSwitchAccount={setChosen}
            onAddAccount={() => setOpen({ what: 'server', account: null, from: null })}
            onPreferences={() => setOpen({ what: 'preferences' })}
            onAddProgram={() => setOpen({ what: 'service', service: null, picked: null })}
            onAddFolder={() => {
              pickFolder().then(
                (picked) => picked && setOpen({ what: 'service', service: null, picked }),
                console.error,
              )
            }}
            onAddOffer={() => setOpen({ what: 'offer', offer: null })}
            onAddConnection={() => setOpen({ what: 'connection', connection: null })}
            onEditService={(service) =>
              setOpen({
                what: 'service',
                service,
                picked: { source: service.source, name: service.title },
              })
            }
            onEditOffer={(offer) => setOpen({ what: 'offer', offer })}
            onEditConnection={(connection) => setOpen({ what: 'connection', connection })}
            onChanged={refresh}
          />,
        ]
    }
  })() as [string, React.ReactNode]

  return (
    <CurrentAccount value={current}>
      <Screens name={name} way={open ? 1 : -1}>
        {screen}
      </Screens>
      <SignInLink onSignedIn={goTo} />
    </CurrentAccount>
  )
}

/** Asks before a link of a web page signs this computer in anywhere. */
function SignInLink({ onSignedIn }: { onSignedIn: (account: string) => void }) {
  const [link, setLink] = useState<Link | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const busy = useBusy()
  useEffect(() => {
    const look = () => {
      api.link().then(
        (found) => {
          setLink(found)
          setRefusal(null)
        },
        (e) => setRefusal(refusalOf(e)),
      )
    }
    look()
    const listening = api.onLink(look)
    return () => {
      listening.then((stop) => stop(), console.error)
    }
  }, [])

  const forget = useCallback(() => {
    setLink(null)
    setRefusal(null)
    api.answerLink(false).catch(console.error)
  }, [])
  const accept = async () => {
    setLink(null)
    try {
      const account = await busy(t('Connecting…'), () => api.answerLink(true))
      if (account) onSignedIn(account)
    } catch (e) {
      setRefusal(refusalOf(e))
    }
  }
  return (
    <Sheet open={link !== null || refusal !== null} onClose={forget}>
      {link && (
        <>
          <h2>{hostOf(link.url)}</h2>
          <p>
            {link.known
              ? t('You are signed in to this server already. Use the new token from now on?')
              : t('Sign this computer in to this server? Only do it if you have just asked for it.')}
          </p>
        </>
      )}
      <Problem refusal={refusal} />
      <div className="answers">
        <Press onClick={forget}>{link ? t('Cancel') : t('Close')}</Press>
        {link && (
          <Press className="primary" autoFocus onClick={() => void accept()}>
            {link.known ? t('Use the new token') : t('Sign in')}
          </Press>
        )}
      </div>
    </Sheet>
  )
}

/** Looks for a release that fits the server on screen. */
function useUpdate(account: string | undefined): string | null {
  const [update, setUpdate] = useState<string | null>(null)
  useEffect(() => {
    if (!account) return
    let gone = false
    const look = async () => {
      const [about, release] = await Promise.all([api.about(), accountApi(account).serverRelease()])
      // The Store brings its own, and may be a day or two behind.
      const found = about.from_store ? null : await findUpdate(about.version, release)
      if (!gone) setUpdate(found)
    }
    // Without a connection there is nothing to have either.
    const quietly = () => void look().catch(console.warn)
    quietly()
    const timer = setInterval(quietly, UPDATE_EVERY)
    return () => {
      gone = true
      clearInterval(timer)
    }
  }, [account])
  return update
}

function sentence(what: News['what']): string {
  switch (what) {
    case 'asleep':
      return t('The program behind it is not running any more.')
    case 'lost':
      return t('The connection to the server is lost. It is tried again and again.')
    case 'offline':
      return t('The computer that shares it is not connected any more.')
    case 'back':
      return t('It works again.')
  }
}

/** Has the system tell what stopped working, for as long as this page lives,
 *  which is as long as the app does. */
function useNews(view: View | null) {
  const memory = useRef<Memory>({})
  useEffect(() => {
    if (!view) return
    let gone = false
    const look = async () => {
      const now = news(memory.current, view, Date.now())
      memory.current = now.memory
      for (const { title, what } of now.said) api.notify(title, sentence(what)).catch(console.error)
      if (now.wait === null) return
      await api.wait(now.wait)
      if (!gone) await look()
    }
    look().catch(console.error)
    return () => {
      gone = true
    }
  }, [view])
}

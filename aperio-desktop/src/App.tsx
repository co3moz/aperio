import { useCallback, useEffect, useState } from 'react'
import {
  api,
  type ConnectionView,
  type OfferView,
  type ServiceView,
  type View,
} from './api.ts'
import { Connect } from './Connect.tsx'
import { Editor, pickFolder, type Picked } from './Editor.tsx'
import { Home } from './Home.tsx'
import { t } from './i18n.ts'
import { OfferEditor } from './Offer.tsx'
import { Preferences } from './Preferences.tsx'
import { findUpdate } from './update.ts'
import { Use } from './Use.tsx'

/** Time between two looks for another release. */
const UPDATE_EVERY = 12 * 60 * 60 * 1000

/** What is open instead of the first screen: something shared or something
 *  used, that is there or new, or the preferences. */
type Editing =
  | { what: 'service'; service: ServiceView | null; picked: Picked | null }
  | { what: 'offer'; offer: OfferView | null }
  | { what: 'connection'; connection: ConnectionView | null }
  | { what: 'preferences' }

export function App() {
  const [view, setView] = useState<View | null>(null)
  const [editing, setEditing] = useState<Editing | null>(null)
  const [update, setUpdate] = useState<string | null>(null)

  const refresh = useCallback(() => {
    api.view().then(setView, console.error)
  }, [])

  useEffect(() => {
    refresh()
    api.nameTray(t('Open Aperio'), t('Quit')).catch(console.error)
    const listening = api.onChange(refresh)
    return () => {
      listening.then((stop) => stop(), console.error)
    }
  }, [refresh])

  const server = view?.server
  useEffect(() => {
    if (!server) return
    const look = async () => {
      const [about, release] = await Promise.all([api.about(), api.serverRelease()])
      setUpdate(await findUpdate(about.version, release))
    }
    // Without a connection there is nothing to have either.
    const quietly = () => void look().catch(console.warn)
    quietly()
    const timer = setInterval(quietly, UPDATE_EVERY)
    return () => clearInterval(timer)
  }, [server])

  if (!view) return null
  if (!view.server) return <Connect onConnected={refresh} />
  const close = () => {
    setEditing(null)
    refresh()
  }
  if (editing?.what === 'service') {
    return <Editor service={editing.service} picked={editing.picked} onClose={close} />
  }
  if (editing?.what === 'offer') return <OfferEditor offer={editing.offer} onClose={close} />
  if (editing?.what === 'preferences') return <Preferences server={view.server} onClose={close} />
  if (editing) {
    const used = view.connections.map((c) => c.tunnel)
    const own = view.offers.map((o) => o.id)
    return <Use connection={editing.connection} used={used} own={own} onClose={close} />
  }
  return (
    <Home
      server={view.server}
      view={view}
      update={update}
      onPreferences={() => setEditing({ what: 'preferences' })}
      onAddProgram={() => setEditing({ what: 'service', service: null, picked: null })}
      onAddFolder={() => {
        pickFolder().then(
          (picked) => picked && setEditing({ what: 'service', service: null, picked }),
          console.error,
        )
      }}
      onAddOffer={() => setEditing({ what: 'offer', offer: null })}
      onEditOffer={(offer) => setEditing({ what: 'offer', offer })}
      onAddConnection={() => setEditing({ what: 'connection', connection: null })}
      onEditService={(service) =>
        setEditing({
          what: 'service',
          service,
          picked: { source: service.source, name: service.title },
        })
      }
      onEditConnection={(connection) => setEditing({ what: 'connection', connection })}
      onChanged={refresh}
    />
  )
}

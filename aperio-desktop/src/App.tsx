import { useCallback, useEffect, useState } from 'react'
import { api, type ConnectionView, type ServiceView, type View } from './api.ts'
import { Connect } from './Connect.tsx'
import { Editor, pickFolder, type Picked } from './Editor.tsx'
import { Home } from './Home.tsx'
import { t } from './i18n.ts'
import { Use } from './Use.tsx'

/** What is open instead of the first screen: something shared or something
 *  used, that is there or new. */
type Editing =
  | { what: 'service'; service: ServiceView | null; picked: Picked | null }
  | { what: 'connection'; connection: ConnectionView | null }

export function App() {
  const [view, setView] = useState<View | null>(null)
  const [editing, setEditing] = useState<Editing | null>(null)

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

  if (!view) return null
  if (!view.server) return <Connect onConnected={refresh} />
  const close = () => {
    setEditing(null)
    refresh()
  }
  if (editing?.what === 'service') {
    return <Editor service={editing.service} picked={editing.picked} onClose={close} />
  }
  if (editing) {
    const used = view.connections.map((c) => c.tunnel)
    return <Use connection={editing.connection} used={used} onClose={close} />
  }
  return (
    <Home
      server={view.server}
      view={view}
      onAddProgram={() => setEditing({ what: 'service', service: null, picked: null })}
      onAddFolder={() => {
        pickFolder().then(
          (picked) => picked && setEditing({ what: 'service', service: null, picked }),
          console.error,
        )
      }}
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

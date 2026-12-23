import { useCallback, useEffect, useState } from 'react'
import { api, type ServiceView, type View } from './api.ts'
import { Connect } from './Connect.tsx'
import { Editor, pickFolder, type Picked } from './Editor.tsx'
import { Home } from './Home.tsx'
import { t } from './i18n.ts'

/** What the editor is open for: a service that is there, or a new one. */
interface Editing {
  service: ServiceView | null
  picked: Picked | null
}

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
  if (editing) {
    return (
      <Editor
        {...editing}
        onClose={() => {
          setEditing(null)
          refresh()
        }}
      />
    )
  }
  return (
    <Home
      server={view.server}
      services={view.services}
      onAddProgram={() => setEditing({ service: null, picked: null })}
      onAddFolder={() => {
        pickFolder().then(
          (picked) => picked && setEditing({ service: null, picked }),
          console.error,
        )
      }}
      onEdit={(service) =>
        setEditing({ service, picked: { source: service.source, name: service.title } })
      }
      onChanged={refresh}
    />
  )
}

import { AppWindowIcon, CableIcon, FolderIcon, LogOutIcon } from 'lucide-react'
import { useState } from 'react'
import { api, type ConnectionView, type ServiceView, type View } from './api.ts'
import { Confirm, ConnectionCard, ServiceCard } from './Cards.tsx'
import { t } from './i18n.ts'
import { Choice, Logo } from './parts.tsx'

interface HomeProps {
  server: string
  view: View
  onAddProgram: () => void
  onAddFolder: () => void
  onAddConnection: () => void
  onEditService: (service: ServiceView) => void
  onEditConnection: (connection: ConnectionView) => void
  onChanged: () => void
}

export function Home(props: HomeProps) {
  const { server, onChanged } = props
  const { services, connections } = props.view
  const [leaving, setLeaving] = useState(false)
  const host = server.replace(/^https?:\/\//, '')
  return (
    <main className="home">
      <header>
        <Logo size={30} />
        <span className="server" title={server}>
          {host}
        </span>
        <button
          type="button"
          className="quiet"
          title={t('Leave this server')}
          aria-label={t('Leave this server')}
          onClick={() => setLeaving(true)}
        >
          <LogOutIcon size={18} />
        </button>
      </header>

      {leaving && (
        <Confirm
          question={t(
            'Leave {server}? Everything here is switched off, and you need the token to come back.',
            { server: host },
          )}
          action={t('Leave')}
          onNo={() => setLeaving(false)}
          onYes={() => api.disconnect().then(onChanged)}
        />
      )}

      <section className="part">
        <h2>{services.length ? t('Shared from here') : t('Share something from this computer')}</h2>
        <ul className="cards">
          {services.map((s) => (
            <li key={s.id}>
              <ServiceCard
                service={s}
                onEdit={() => props.onEditService(s)}
                onChanged={onChanged}
              />
            </li>
          ))}
        </ul>
        <Choice
          icon={<AppWindowIcon size={26} />}
          title={t('A program')}
          hint={t('Something running on this computer, such as a website you are building')}
          onClick={props.onAddProgram}
        />
        <Choice
          icon={<FolderIcon size={26} />}
          title={t('A folder')}
          hint={t('Its files, as a website')}
          onClick={props.onAddFolder}
        />
      </section>

      <section className="part">
        <h2>
          {connections.length ? t('Used from elsewhere') : t('Use something from another computer')}
        </h2>
        <ul className="cards">
          {connections.map((c) => (
            <li key={c.tunnel}>
              <ConnectionCard
                connection={c}
                onEdit={() => props.onEditConnection(c)}
                onChanged={onChanged}
              />
            </li>
          ))}
        </ul>
        <Choice
          icon={<CableIcon size={26} />}
          title={t('A shared connection')}
          hint={t('Such as a database, a remote desktop or a game server')}
          onClick={props.onAddConnection}
        />
      </section>

      {[...services, ...connections].some((one) => one.on) && (
        <footer>{t('This keeps working when you close the window.')}</footer>
      )}
    </main>
  )
}

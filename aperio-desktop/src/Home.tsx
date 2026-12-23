import { AppWindowIcon, CableIcon, FolderIcon, PlugIcon, SettingsIcon } from 'lucide-react'
import { useState } from 'react'
import {
  api,
  refusalOf,
  type ConnectionView,
  type Import,
  type OfferView,
  type Refusal,
  type ServiceView,
  type View,
} from './api.ts'
import { ConnectionCard, OfferCard, ServiceCard } from './Cards.tsx'
import { t } from './i18n.ts'
import { Choice, Logo, Problem } from './parts.tsx'

interface HomeProps {
  server: string
  view: View
  /** Another release of this app, when there is one to have. */
  update: string | null
  onPreferences: () => void
  onAddProgram: () => void
  onAddFolder: () => void
  onAddOffer: () => void
  onAddConnection: () => void
  onEditService: (service: ServiceView) => void
  onEditOffer: (offer: OfferView) => void
  onEditConnection: (connection: ConnectionView) => void
  onChanged: () => void
}

export function Home(props: HomeProps) {
  const { server, onChanged } = props
  const { services, offers, connections } = props.view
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
          title={t('Preferences')}
          aria-label={t('Preferences')}
          onClick={props.onPreferences}
        >
          <SettingsIcon size={18} />
        </button>
      </header>

      {props.update && <Update version={props.update} />}

      <section className="part">
        <h2>
          {services.length + offers.length
            ? t('Shared from here')
            : t('Share something from this computer')}
        </h2>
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
          {offers.map((o) => (
            <li key={o.id}>
              <OfferCard offer={o} onEdit={() => props.onEditOffer(o)} onChanged={onChanged} />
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
        <Choice
          icon={<PlugIcon size={26} />}
          title={t('A connection')}
          hint={t('For other computers: a database, a remote desktop or a game server')}
          onClick={props.onAddOffer}
        />
        <FromFile onChanged={onChanged} />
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

      {[...services, ...offers, ...connections].some((one) => one.on) && (
        <footer>{t('This keeps working when you close the window.')}</footer>
      )}
    </main>
  )
}

function Update({ version }: { version: string }) {
  return (
    <div className="card update">
      <p>{t('Aperio {version} is out, and fits your server.', { version })}</p>
      <button type="button" onClick={() => api.openDownload(version).catch(console.error)}>
        {t('Download')}
      </button>
    </div>
  )
}

/** For whoever ran the client by hand until now. */
function FromFile({ onChanged }: { onChanged: () => void }) {
  const [done, setDone] = useState<Import | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const pick = () => {
    setDone(null)
    setRefusal(null)
    api
      .pickImport()
      .then(setDone, (e) => setRefusal(refusalOf(e)))
      .finally(onChanged)
  }
  return (
    <>
      <button type="button" className="link" onClick={pick}>
        {t('You have an aperio.yaml? Take it over')}
      </button>
      {done && (
        // What was added is above it, and has pushed it out of sight.
        <div role="status" ref={(it) => it?.scrollIntoView({ block: 'nearest' })}>
          {done.added > 0 ? (
            <p>
              {t(
                'Added {count}, switched off. Stop the client that ran them before you switch them on.',
                { count: done.added },
              )}
            </p>
          ) : (
            <p>{t('Nothing in it was new.')}</p>
          )}
          {done.left_out.length > 0 && (
            <small>{t('Not taken over: {keys}', { keys: done.left_out.join(', ') })}</small>
          )}
        </div>
      )}
      <Problem refusal={refusal} />
    </>
  )
}

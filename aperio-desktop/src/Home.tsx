import {
  AppWindowIcon,
  CableIcon,
  ChevronDownIcon,
  DownloadIcon,
  FolderIcon,
  PlugIcon,
  PlusIcon,
  SettingsIcon,
} from 'lucide-react'
import { motion } from 'motion/react'
import { useEffect, useRef, useState } from 'react'
import {
  api,
  hostOf,
  refusalOf,
  useAccount,
  type Account,
  type ConnectionView,
  type Import,
  type OfferView,
  type Refusal,
  type ServiceView,
} from './api.ts'
import { useBusy } from './busy.tsx'
import { ConnectionCard, OfferCard, ServiceCard } from './Cards.tsx'
import { t } from './i18n.ts'
import { Logo } from './Logo.tsx'
import { BOUNCE, Cascade, Entries, Press, Reveal, Step } from './moves.tsx'
import { Choice, Problem } from './parts.tsx'

interface HomeProps {
  account: Account
  accounts: Account[]
  /** Another release of this app, when there is one to have. */
  update: string | null
  onSwitchAccount: (id: string) => void
  onAddAccount: () => void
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
  const { account, onChanged } = props
  const { services, offers, connections } = account
  const shared = [
    ...services.map((service) => ({ id: `s/${service.id}`, service })),
    ...offers.map((offer) => ({ id: `o/${offer.id}`, offer })),
  ]
  return (
    <main className="home">
      <Header {...props} />

      <Reveal open={props.update !== null}>
        <Update version={props.update ?? ''} />
      </Reveal>

      <Cascade className="part">
        <Step>
          <h2>
            {shared.length ? t('Shared from here') : t('Share something from this computer')}
          </h2>
        </Step>
        <Entries of={shared} id={(one) => one.id} className="cards">
          {(one) =>
            'service' in one ? (
              <ServiceCard
                service={one.service}
                onEdit={() => props.onEditService(one.service)}
                onChanged={onChanged}
              />
            ) : (
              <OfferCard
                offer={one.offer}
                onEdit={() => props.onEditOffer(one.offer)}
                onChanged={onChanged}
              />
            )
          }
        </Entries>
        <motion.div layout="position" className={shared.length ? 'choices compact' : 'choices'}>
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
        </motion.div>
        <Step>
          <FromFile onChanged={onChanged} />
        </Step>
      </Cascade>

      <Cascade className="part">
        <Step>
          <h2>
            {connections.length
              ? t('Used from elsewhere')
              : t('Use something from another computer')}
          </h2>
        </Step>
        <Entries of={connections} id={(c) => c.tunnel} className="cards">
          {(c) => (
            <ConnectionCard
              connection={c}
              onEdit={() => props.onEditConnection(c)}
              onChanged={onChanged}
            />
          )}
        </Entries>
        <Choice
          icon={<CableIcon size={26} />}
          title={t('A shared connection')}
          hint={t('Such as a database, a remote desktop or a game server')}
          onClick={props.onAddConnection}
        />
      </Cascade>

      <Reveal open={isAnythingOn(account)}>
        <footer>{t('This keeps working when you close the window.')}</footer>
      </Reveal>
    </main>
  )
}

const things = (account: Account) => [
  ...account.services,
  ...account.offers,
  ...account.connections,
]

const isAnythingOn = (account: Account) => things(account).some((one) => one.on)

/** How everything that is on over a server is doing, as one word. */
function stateOf(account: Account): string {
  const on = things(account).filter((one) => one.on)
  if (!on.length) return 'off'
  const states = on.map((one) => one.status?.state ?? 'connecting')
  if (states.includes('problem')) return 'problem'
  return states.every((state) => state === 'up') ? 'up' : 'connecting'
}

/** The server that is on screen, and the way to the others. */
function Header({ account, accounts, ...props }: HomeProps) {
  const [open, setOpen] = useState(false)
  const pick = (id: string) => {
    setOpen(false)
    props.onSwitchAccount(id)
  }
  return (
    <header>
      <div className="bar">
        <motion.span
          className="logo"
          whileHover={{ rotate: 360, scale: 1.1 }}
          transition={{ duration: 0.7 }}
        >
          <Logo size={30} />
        </motion.span>
        <Press
          className="server"
          aria-expanded={open}
          title={t('Your servers')}
          onClick={() => setOpen(!open)}
        >
          <i className="dot" data-state={stateOf(account)} />
          <span>{hostOf(account.url)}</span>
          <motion.span className="swap" animate={{ rotate: open ? 180 : 0 }} transition={BOUNCE}>
            <ChevronDownIcon size={16} />
          </motion.span>
        </Press>
        <Press
          className="quiet"
          title={t('Preferences')}
          aria-label={t('Preferences')}
          whileHover={{ rotate: 60 }}
          onClick={props.onPreferences}
        >
          <SettingsIcon size={18} />
        </Press>
      </div>
      <Reveal open={open}>
        <Cascade className="servers">
          {accounts.map((one) => (
            <Step key={one.id}>
              <button type="button" data-here={one.id === account.id || undefined} onClick={() => pick(one.id)}>
                {one.id === account.id && (
                  <motion.span layoutId="here" className="chosen-one" transition={BOUNCE} />
                )}
                <i className="dot" data-state={stateOf(one)} />
                <span>{hostOf(one.url)}</span>
                <small>{things(one).filter((thing) => thing.on).length}</small>
              </button>
            </Step>
          ))}
          <Step>
            <button type="button" className="new" onClick={props.onAddAccount}>
              <PlusIcon size={16} /> {t('Another server')}
            </button>
          </Step>
        </Cascade>
      </Reveal>
    </header>
  )
}

function Update({ version }: { version: string }) {
  return (
    <div className="card update">
      <p>{t('Aperio {version} is out, and fits your server.', { version })}</p>
      <Press onClick={() => void api.openDownload(version).catch(console.error)}>
        <DownloadIcon size={16} /> {t('Download')}
      </Press>
    </div>
  )
}

/** For whoever ran the client by hand until now. */
function FromFile({ onChanged }: { onChanged: () => void }) {
  const account = useAccount()
  const busy = useBusy()
  const [done, setDone] = useState<Import | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const pick = async () => {
    setDone(null)
    setRefusal(null)
    try {
      if (await api.pickFile()) {
        setDone(await busy(t('Checking your file…'), account.importPicked))
      }
    } catch (e) {
      setRefusal(refusalOf(e))
    } finally {
      onChanged()
    }
  }
  // What was added is above it, and has pushed it out of sight.
  const said = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!done) return
    const timer = setTimeout(
      () => said.current?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }),
      400,
    )
    return () => clearTimeout(timer)
  }, [done])
  return (
    <>
      <Press className="link" onClick={() => void pick()}>
        {t('You have an aperio.yaml? Take it over')}
      </Press>
      <Reveal open={done !== null}>
        <div role="status" className="done" ref={said}>
          <p>
            {done && done.added > 0
              ? t(
                  'Added {count}, switched off. Stop the client that ran them before you switch them on.',
                  { count: done.added },
                )
              : t('Nothing in it was new.')}
          </p>
          {done && done.left_out.length > 0 && (
            <small>{t('Not taken over: {keys}', { keys: done.left_out.join(', ') })}</small>
          )}
        </div>
      </Reveal>
      <Problem refusal={refusal} />
    </>
  )
}

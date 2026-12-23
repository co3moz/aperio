import { AppWindowIcon, PencilIcon, PlusIcon, SearchIcon, Trash2Icon } from 'lucide-react'
import { useState } from 'react'
import { Term } from './Term'
import { toast } from 'sonner'
import { CopyButton, EmptyRow, SectionHeader, SkeletonRows } from './shared'
import { HostLink, TintBadge, type Tint } from './badges'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Spinner } from '@/components/ui/spinner'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { useStream } from '@/hooks/useStream'
import { api, ApiError, type TokenView } from '@/lib/api'
import { desktopLink } from '@/lib/desktopLink'
import { formatExpiry, NO_VALUE, splitList } from '@/lib/format'
import { cn } from '@/lib/utils'
import { useI18n } from '@/i18n'
import { useHasRole } from '@/lib/session'

function BadgeList({
  items,
  fallback,
  tint,
  hosts,
}: {
  items: string[]
  fallback: string
  tint: Tint
  /** The items are hostnames: each one that is an address opens the site. */
  hosts?: boolean
}) {
  const shown = items.length ? items : [fallback]
  return (
    <div className="flex flex-wrap gap-1">
      {shown.map((item) =>
        hosts ? (
          <HostLink key={item} host={item}>
            <TintBadge tint={tint}>{item}</TintBadge>
          </HostLink>
        ) : (
          <TintBadge key={item} tint={tint}>
            {item}
          </TintBadge>
        ),
      )}
    </div>
  )
}

interface TokenFormState {
  name: string
  hostnames: string
  paths: string
  ips: string
  ttl: string
  maxRps: string
  dailyMaxMb: string
  /** Parallel connections per service; empty = the server's own ceiling. */
  maxConnections: string
  allowPublic: boolean
  allowServerSide: boolean
  allowBind: boolean
  allowExpose: boolean
  allowOtel: boolean
  /** Comma-separated topic filters; empty means messaging is not permitted. */
  topics: string
  canary: boolean
}

function formFromToken(tok: TokenView | null): TokenFormState {
  return {
    name: tok?.name ?? '',
    hostnames: tok ? (tok.hostnames.length ? tok.hostnames : ['*']).join(', ') : '*',
    paths: tok ? (tok.paths.length ? tok.paths : ['*']).join(', ') : '*',
    ips: tok ? (tok.allowed_ips.length ? tok.allowed_ips : ['0.0.0.0/0']).join(', ') : '0.0.0.0/0',
    ttl: '',
    maxRps: tok?.max_rps != null ? String(tok.max_rps) : '',
    dailyMaxMb: tok?.daily_max_bytes != null ? String(tok.daily_max_bytes / (1024 * 1024)) : '',
    maxConnections: tok?.max_connections != null ? String(tok.max_connections) : '',
    allowPublic: tok?.allow_public ?? false,
    allowServerSide: tok?.allow_server_side ?? false,
    allowBind: tok?.allow_bind ?? false,
    allowExpose: tok?.allow_expose ?? false,
    allowOtel: tok?.allow_otel ?? false,
    topics: (tok?.topics ?? []).join(', '),
    canary: tok?.canary ?? false,
  }
}

// Quick-fill presets for the create dialog: common token shapes so an operator
// does not hand-tune the TTL each time.
const TOKEN_PRESETS: { label: string; patch: Partial<TokenFormState> }[] = [
  { label: 'CI preview', patch: { ttl: '86400', maxRps: '', canary: false } },
  { label: '30-day', patch: { ttl: '2592000' } },
  { label: 'Long-lived', patch: { ttl: '' } },
  // What somebody can click there needs these.
  {
    label: 'Aperio Desktop',
    patch: { ttl: '', allowPublic: true, allowBind: true, allowExpose: true },
  },
]

// Shared create/edit dialog. In edit mode the name is fixed and the TTL field
// means "new lifetime from now" (0 = never expires, empty = keep current).
function TokenFormDialog({
  editing,
  onSaved,
  onCreated,
}: {
  editing: TokenView | null
  onSaved: () => void
  onCreated: (secret: string) => void
}) {
  const { t } = useI18n()
  const [open, setOpen] = useState(false)
  const [form, setForm] = useState<TokenFormState>(formFromToken(editing))
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const openDialog = (next: boolean) => {
    if (next) {
      setForm(formFromToken(editing))
      setError(null)
    }
    setOpen(next)
  }

  const set =
    (key: keyof TokenFormState) =>
    (e: React.ChangeEvent<HTMLInputElement>): void =>
      setForm((f) => ({ ...f, [key]: e.target.value }))

  const submit = async () => {
    setBusy(true)
    setError(null)
    const ttl = parseInt(form.ttl, 10)
    // Empty input = keep current (edit) / no limit (create); 0 clears on edit.
    const maxRps = form.maxRps.trim() === '' ? NaN : Number(form.maxRps)
    const dailyMb = form.dailyMaxMb.trim() === '' ? NaN : Number(form.dailyMaxMb)
    const maxConnections =
      form.maxConnections.trim() === '' ? NaN : Math.floor(Number(form.maxConnections))
    const dailyBytes = Number.isNaN(dailyMb) ? NaN : Math.round(dailyMb * 1024 * 1024)
    try {
      if (editing) {
        await api.updateToken(editing.id, {
          hostnames: splitList(form.hostnames),
          paths: splitList(form.paths),
          allowed_ips: splitList(form.ips),
          ...(Number.isNaN(ttl) || ttl < 0 ? {} : { ttl_seconds: ttl }),
          ...(Number.isNaN(maxRps) || maxRps < 0 ? {} : { max_rps: maxRps }),
          ...(Number.isNaN(dailyBytes) || dailyBytes < 0 ? {} : { daily_max_bytes: dailyBytes }),
          ...(Number.isNaN(maxConnections) || maxConnections < 0
            ? {}
            : { max_connections: maxConnections }),
          allow_public: form.allowPublic,
          allow_server_side: form.allowServerSide,
          allow_bind: form.allowBind,
          allow_expose: form.allowExpose,
          allow_otel: form.allowOtel,
          topics: splitList(form.topics),
          canary: form.canary,
        })
        onSaved()
        toast.success(t('Token "{name}" updated', { name: editing.name }))
      } else {
        if (!form.name.trim()) {
          setError(t('Token name is required'))
          return
        }
        const created = await api.createToken({
          name: form.name.trim(),
          hostnames: splitList(form.hostnames),
          paths: splitList(form.paths),
          allowed_ips: splitList(form.ips),
          ...(Number.isNaN(ttl) || ttl <= 0 ? {} : { ttl_seconds: ttl }),
          ...(Number.isNaN(maxRps) || maxRps <= 0 ? {} : { max_rps: maxRps }),
          ...(Number.isNaN(dailyBytes) || dailyBytes <= 0 ? {} : { daily_max_bytes: dailyBytes }),
          ...(Number.isNaN(maxConnections) || maxConnections <= 0
            ? {}
            : { max_connections: maxConnections }),
          allow_public: form.allowPublic,
          allow_server_side: form.allowServerSide,
          allow_bind: form.allowBind,
          allow_expose: form.allowExpose,
          allow_otel: form.allowOtel,
          topics: splitList(form.topics),
          canary: form.canary,
        })
        onSaved()
        onCreated(created.token)
        toast.success(t('Token "{name}" created', { name: form.name.trim() }))
      }
      setOpen(false)
    } catch (e) {
      setError(e instanceof ApiError ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  // Only the string-valued fields use this text helper; allowPublic has its
  // own checkbox below.
  type TextKey = {
    [K in keyof TokenFormState]: TokenFormState[K] extends string ? K : never
  }[keyof TokenFormState]
  const field = (label: string, key: TextKey, placeholder: string) => (
    <div className="grid gap-2">
      <Label htmlFor={`tok-${key}`}>{label}</Label>
      <Input id={`tok-${key}`} value={form[key]} onChange={set(key)} placeholder={placeholder} />
    </div>
  )

  return (
    <Dialog open={open} onOpenChange={openDialog}>
      <DialogTrigger
        render={
          editing ? <Button size="xs" variant="outline" /> : <Button size="sm" />
        }
      >
        {editing ? (
          <>
            <PencilIcon /> {t('Edit')}
          </>
        ) : (
          <>
            <PlusIcon /> {t('Create Token')}
          </>
        )}
      </DialogTrigger>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{editing ? t('Edit token "{name}"', { name: editing.name }) : t('Create API token')}</DialogTitle>
          <DialogDescription>
            {editing
              ? t('Adjusts the token scope in place; the secret never changes.')
              : t('Creates a dynamic tunnel token with a restricted scope.')}
          </DialogDescription>
        </DialogHeader>
        <div className="grid gap-4">
          {!editing && field(t('Name'), 'name', 'staging deploys')}
          {!editing && (
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-xs text-muted-foreground">{t('Presets')}:</span>
              {TOKEN_PRESETS.map((p) => (
                <Button
                  key={p.label}
                  type="button"
                  size="xs"
                  variant="outline"
                  onClick={() => setForm((f) => ({ ...f, ...p.patch }))}
                >
                  {t(p.label)}
                </Button>
              ))}
            </div>
          )}
          {field(t('Allowed hostnames (comma separated, * = all)'), 'hostnames', '*')}
          {field(t('Allowed path binds (comma separated, * = all)'), 'paths', '*')}
          {field(t('Allowed source IPs / CIDRs'), 'ips', '0.0.0.0/0')}
          {field(
            t('Message topics (comma separated, empty = no messaging)'),
            'topics',
            'deploy/#, $aperio/client/+',
          )}
          {field(
            editing
              ? t('New lifetime in seconds from now (0 = never, empty = keep)')
              : t('Lifetime in seconds (empty = never expires)'),
            'ttl',
            '',
          )}
          {field(
            editing
              ? t('Rate limit (req/s, 0 = no limit, empty = keep)')
              : t('Rate limit (req/s, empty = no limit)'),
            'maxRps',
            '',
          )}
          {field(
            editing
              ? t('Daily traffic quota (MB, 0 = no quota, empty = keep)')
              : t('Daily traffic quota (MB, empty = no quota)'),
            'dailyMaxMb',
            '',
          )}
          {field(
            editing
              ? t('Parallel connections per service (0 = server default, empty = keep)')
              : t('Parallel connections per service (empty = server default)'),
            'maxConnections',
            '',
          )}
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={form.allowPublic}
              onCheckedChange={(v) => setForm((f) => ({ ...f, allowPublic: v === true }))}
            />
            {t('May publish public services (visitor auth gate skipped)')}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={form.allowServerSide}
              onCheckedChange={(v) => setForm((f) => ({ ...f, allowServerSide: v === true }))}
            />
            {t('May ask the server to reach a target itself (server_side)')}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={form.allowBind}
              onCheckedChange={(v) => setForm((f) => ({ ...f, allowBind: v === true }))}
            />
            {t("May bind other clients' tunnels in this organization")}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={form.allowExpose}
              onCheckedChange={(v) => setForm((f) => ({ ...f, allowExpose: v === true }))}
            />
            {t('May open public TCP/UDP ports for its own tunnels')}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={form.allowOtel}
              onCheckedChange={(v) => setForm((f) => ({ ...f, allowOtel: v === true }))}
            />
            {t("May send OpenTelemetry exports through the server's bridge")}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={form.canary}
              onCheckedChange={(v) => setForm((f) => ({ ...f, canary: v === true }))}
            />
            {t('Canary token (any use triggers a breach alert)')}
          </label>
          {error && <p className="text-sm text-destructive">{error}</p>}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => setOpen(false)}>
            {t('Cancel')}
          </Button>
          <Button onClick={submit} disabled={busy}>
            {busy && <Spinner />} {editing ? t('Save') : t('Create')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

// Shows the freshly created secret exactly once, with a copy button.
function CreatedTokenDialog({ secret, onClose }: { secret: string | null; onClose: () => void }) {
  const { t } = useI18n()
  const runLine = `aperio-client 3000 --server-url ${window.location.origin} --server-token ${secret ?? ''}`
  return (
    <Dialog
      open={secret !== null}
      onOpenChange={(open) => {
        if (!open) onClose()
      }}
    >
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t('Token created')}</DialogTitle>
          <DialogDescription>{t('Copy it now, it will NOT be shown again.')}</DialogDescription>
        </DialogHeader>
        <div className="flex items-center gap-3">
          <code className="min-w-0 flex-1 break-all rounded-2xl bg-muted px-3 py-2 font-mono text-sm">
            {secret}
          </code>
          <CopyButton value={secret ?? ''} size="sm" />
        </div>
        {/* The next thing anyone does with a token is run a client with it,
            so the line to run is here rather than two pages away. */}
        <div className="flex flex-col gap-2">
          <span className="text-xs font-medium text-muted-foreground">{t('Run the client with it')}</span>
          <div className="flex items-start gap-3">
            <pre className="min-w-0 flex-1 overflow-x-auto rounded-2xl bg-muted px-3 py-2 font-mono text-xs">
              {runLine}
            </pre>
            <CopyButton value={runLine} size="sm" />
          </div>
          <span className="text-xs text-muted-foreground">
            {t('Replace 3000 with your service\'s port; the Clients page has a wizard for Docker and yaml.')}
          </span>
        </div>
        <div className="flex flex-col gap-2">
          <span className="text-xs font-medium text-muted-foreground">
            {t('Or without a terminal')}
          </span>
          <Button
            variant="outline"
            render={<a href={desktopLink(window.location.origin, secret ?? '')} />}
          >
            <AppWindowIcon /> {t('Open in Aperio Desktop')}
          </Button>
          <span className="text-xs text-muted-foreground">
            {t('Signs the app on this computer in to this server. It has to be installed.')}
          </span>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t('Close')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function RevokeButton({ token, onDone }: { token: TokenView; onDone: () => void }) {
  const { t } = useI18n()
  const [busy, setBusy] = useState(false)

  const revoke = async () => {
    setBusy(true)
    try {
      await api.revokeToken(token.id)
      toast.info(t('Token "{name}" revoked', { name: token.name }))
      onDone()
    } catch {
      toast.error(t('Could not revoke token "{name}"', { name: token.name }))
    } finally {
      setBusy(false)
    }
  }

  return (
    <AlertDialog>
      <AlertDialogTrigger render={<Button size="xs" variant="destructive" disabled={busy} />}>
        <Trash2Icon /> {t('Revoke')}
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {t('Revoke token "{name}" ({prefix}…)?', { name: token.name, prefix: token.token_prefix })}
          </AlertDialogTitle>
          <AlertDialogDescription>
            {t('New connections with this token will be rejected.')}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t('Cancel')}</AlertDialogCancel>
          <AlertDialogAction
            className="bg-destructive/10 text-destructive hover:bg-destructive/20"
            onClick={() => void revoke()}
          >
            {t('Revoke')}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

export function TokensSection() {
  const { t, lang } = useI18n()
  const canMutate = useHasRole('operator')
  const { data: tokens, refresh } = useStream('tokens', api.tokens, 10_000)
  const [createdSecret, setCreatedSecret] = useState<string | null>(null)
  const [search, setSearch] = useState('')
  const needle = search.trim().toLowerCase()
  const shown = tokens?.filter(
    (tok) =>
      !needle ||
      [tok.name, tok.token_prefix, ...tok.hostnames, ...tok.paths].some((v) => v.toLowerCase().includes(needle)),
  ) ?? null

  return (
    <section className="flex flex-col gap-3">
      <SectionHeader title={t('API Tokens')}>
        <div className="relative">
          <SearchIcon className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
          <Input
            placeholder={t('Search tokens…')}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            className="w-56 pl-8"
          />
        </div>
        {canMutate && <TokenFormDialog editing={null} onSaved={refresh} onCreated={setCreatedSecret} />}
      </SectionHeader>
      <Card className="overflow-hidden py-0">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>{t('Name')}</TableHead>
              <TableHead>{t('Prefix')}</TableHead>
              <TableHead>{t('Hostnames')}</TableHead>
              <TableHead>{t('Paths')}</TableHead>
              <TableHead>{t('Allowed IPs')}</TableHead>
              <TableHead>{t('Limits')}</TableHead>
              <TableHead>{t('Expires')}</TableHead>
              <TableHead className="text-right">{t('Actions')}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {shown === null ? (
              <SkeletonRows rows={4} cols={8} />
            ) : shown.length === 0 ? (
              <EmptyRow colSpan={8}>
                {needle ? t('Nothing matches "{search}"', { search }) : t('No dynamic tokens created')}
              </EmptyRow>
            ) : (
              shown.map((tok) => (
                <TableRow key={tok.id}>
                  <TableCell className="font-medium">{tok.name}</TableCell>
                  <TableCell>
                    <code className="font-mono text-xs">{tok.token_prefix}…</code>
                  </TableCell>
                  <TableCell>
                    <BadgeList items={tok.hostnames} fallback="*" tint="lime" hosts />
                  </TableCell>
                  <TableCell>
                    <BadgeList items={tok.paths} fallback="*" tint="lime" />
                  </TableCell>
                  <TableCell>
                    <BadgeList items={tok.allowed_ips} fallback="0.0.0.0/0" tint="gray" />
                  </TableCell>
                  <TableCell>
                    <div className="flex flex-wrap gap-1">
                      {tok.max_rps != null && <TintBadge tint="amber">{tok.max_rps} req/s</TintBadge>}
                      {tok.daily_max_bytes != null && (
                        <TintBadge tint="amber">
                          {Math.round(tok.daily_max_bytes / (1024 * 1024))} MB/day
                        </TintBadge>
                      )}
                      {tok.allow_public && <TintBadge tint="green">{t('public ok')}</TintBadge>}
                      {tok.allow_bind && (
                        <Term k="bind">
                          <TintBadge tint="blue">{t('may bind')}</TintBadge>
                        </Term>
                      )}
                      {tok.allow_expose && <TintBadge tint="blue">{t('may open ports')}</TintBadge>}
                      {tok.allow_otel && <TintBadge tint="blue">{t('may export otel')}</TintBadge>}
                      {tok.topics.length > 0 && (
                        <TintBadge tint="blue">
                          {t('{count} topic(s)', { count: tok.topics.length })}
                        </TintBadge>
                      )}
                      {tok.canary && (
                        <Term k="canary">
                          <TintBadge tint="red">{t('canary')}</TintBadge>
                        </Term>
                      )}
                      {tok.max_rps == null &&
                        tok.daily_max_bytes == null &&
                        !tok.allow_public &&
                        !tok.canary && (
                        <span className="text-muted-foreground">{NO_VALUE}</span>
                      )}
                    </div>
                  </TableCell>
                  <TableCell>
                    <div className="flex items-center gap-1.5">
                      <span className={cn('text-sm', tok.expired && 'text-destructive')}>
                        {formatExpiry(tok.expires_at, tok.expired, t, lang)}
                      </span>
                      {!tok.expired &&
                        tok.expires_at != null &&
                        tok.expires_at * 1000 - Date.now() < 24 * 3600 * 1000 && (
                          <TintBadge tint="amber">{t('expiring soon')}</TintBadge>
                        )}
                    </div>
                  </TableCell>
                  <TableCell>
                    <div className="flex justify-end gap-2">
                      {canMutate ? (
                        <>
                          <TokenFormDialog editing={tok} onSaved={refresh} onCreated={setCreatedSecret} />
                          <RevokeButton token={tok} onDone={refresh} />
                        </>
                      ) : (
                        <span className="text-muted-foreground">-</span>
                      )}
                    </div>
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </Card>
      <CreatedTokenDialog secret={createdSecret} onClose={() => setCreatedSecret(null)} />
    </section>
  )
}

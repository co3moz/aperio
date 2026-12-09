import {
  CheckCircle2Icon,
  ChevronRightIcon,
  CircleAlertIcon,
  RefreshCwIcon,
  ShieldAlertIcon,
  TriangleAlertIcon,
} from 'lucide-react'
import { useCallback, useEffect, useMemo, useState } from 'react'
import { toast } from 'sonner'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from '@/components/ui/sheet'
import { Skeleton } from '@/components/ui/skeleton'
import { SectionHeader, rowKeys } from './shared'
import { useI18n } from '@/i18n'
import {
  api,
  type ModuleLifecycle,
  type ModuleMode,
  type ModulesInventory,
  type ModuleView,
} from '@/lib/api'
import { useCapabilities } from '@/lib/capabilities'
import { translateModuleText } from '@/lib/moduleI18n'
import {
  computeAffectedTargets,
  computeSingleModuleDiff,
  type AffectedTarget,
  type LiveImpactSnapshot,
  type ModuleChangePlan,
} from '@/lib/moduleImpact'
import { cn } from '@/lib/utils'

const STATUS_DOT: Record<ModuleLifecycle, string> = {
  active: 'bg-emerald-500',
  'on-demand': 'bg-amber-500',
  disabled: 'bg-muted-foreground/45',
  dormant: 'bg-sky-500',
  faulted: 'bg-red-500',
}

const STATUS_TONE: Record<ModuleLifecycle, string> = {
  active: 'border-emerald-500/35 bg-emerald-500/12 text-emerald-700 dark:text-emerald-400',
  'on-demand': 'border-amber-500/35 bg-amber-500/12 text-amber-700 dark:text-amber-400',
  disabled: 'border-border bg-secondary/75 text-muted-foreground',
  dormant: 'border-sky-500/35 bg-sky-500/12 text-sky-700 dark:text-sky-400',
  faulted: 'border-red-500/35 bg-red-500/12 text-red-700 dark:text-red-400',
}

const SEG_ACTIVE =
  'border-emerald-500/40 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300'
const SEG_ONDEMAND =
  'border-amber-500/40 bg-amber-500/15 text-amber-700 dark:text-amber-300'
const SEG_DISABLED =
  'border-foreground/15 bg-secondary text-foreground'
const SEG_IDLE =
  'border-transparent bg-transparent text-muted-foreground hover:bg-secondary/60 hover:text-foreground'

interface PendingAction {
  mod: ModuleView
  nextMode: ModuleMode
  plan: ModuleChangePlan
}

async function inspectLiveImpact(disablingIds: string[]): Promise<{
  connectedClients: number
  affected: AffectedTarget[]
}> {
  const off = new Set(disablingIds)
  const [statsRes, tunnelsRes, subsRes, scalingRes, maintRes, webhooksRes, inboxRes, cacheRes] =
    await Promise.allSettled([
      api.stats(),
      off.has('tunnels') || off.has('exposes') ? api.declaredTunnels() : Promise.resolve([]),
      off.has('pubsub') ? api.subscribers() : Promise.resolve([]),
      off.has('scaling') ? api.scaling() : Promise.resolve([]),
      off.has('maintenance') ? api.maintenance() : Promise.resolve([]),
      off.has('webhooks') ? api.webhooks() : Promise.resolve([]),
      off.has('inbox') ? api.inbox() : Promise.resolve([]),
      off.has('cache') ? api.cacheStats() : Promise.resolve(null),
    ])

  const activeClients = statsRes.status === 'fulfilled' ? statsRes.value.active_clients : []
  const snapshot: LiveImpactSnapshot = {
    activeClients,
    declaredTunnels: tunnelsRes.status === 'fulfilled' ? tunnelsRes.value : [],
    subscribers: subsRes.status === 'fulfilled' ? subsRes.value : [],
    scaling: scalingRes.status === 'fulfilled' ? scalingRes.value : [],
    maintenance: maintRes.status === 'fulfilled' ? maintRes.value : [],
    webhooks: webhooksRes.status === 'fulfilled' ? webhooksRes.value : [],
    inboxCount: inboxRes.status === 'fulfilled' ? inboxRes.value.length : 0,
    cacheStats: cacheRes.status === 'fulfilled' ? cacheRes.value : null,
  }

  return {
    connectedClients: statsRes.status === 'fulfilled' ? statsRes.value.connected_clients_count : 0,
    affected: computeAffectedTargets(disablingIds, snapshot),
  }
}

function formatCategory(cat: string): string {
  return cat
    .split('-')
    .map((part) => (part ? part[0].toUpperCase() + part.slice(1) : part))
    .join(' ')
}

export function ModulesSection() {
  const { lang, t } = useI18n()
  const { refresh: refreshCapabilities } = useCapabilities()
  const [inventory, setInventory] = useState<ModulesInventory | null>(null)
  const [loading, setLoading] = useState(true)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [selectedId, setSelectedId] = useState<string | null>(null)

  const [pendingAction, setPendingAction] = useState<PendingAction | null>(null)
  const [checkingImpact, setCheckingImpact] = useState(false)
  const [connectedClients, setConnectedClients] = useState(0)
  const [affectedTargets, setAffectedTargets] = useState<AffectedTarget[]>([])

  const load = useCallback(async () => {
    setLoading(true)
    try {
      const data = await api.modules()
      setInventory(data)
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e))
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void load()
  }, [load])

  const openConfirmation = (action: PendingAction) => {
    setPendingAction(action)
    setAffectedTargets([])
    setConnectedClients(0)
    setCheckingImpact(true)
    const disabling = [...action.plan.willDisable, ...action.plan.affectedDependents]
    void inspectLiveImpact(disabling)
      .then((res) => {
        setConnectedClients(res.connectedClients)
        setAffectedTargets(res.affected)
      })
      .finally(() => {
        setCheckingImpact(false)
      })
  }

  const executeChangeMode = async (id: string, mode: ModuleMode) => {
    setBusyId(id)
    try {
      await api.setModuleMode(id, mode)
      toast.success(t('Updated module {id}', { id }))
      await load()
      refreshCapabilities()
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e))
    } finally {
      setBusyId(null)
    }
  }

  const requestModeChange = (mod: ModuleView, nextMode: ModuleMode) => {
    if (!inventory) return
    if (
      (nextMode === 'enabled' && mod.state === 'active') ||
      (nextMode === 'on-demand' && mod.state === 'on-demand') ||
      (nextMode === 'disabled' && mod.state === 'disabled')
    ) {
      return
    }
    if (nextMode === 'enabled') {
      void executeChangeMode(mod.id, nextMode)
      return
    }
    const plan = computeSingleModuleDiff(inventory, mod, nextMode)
    openConfirmation({ mod, nextMode, plan })
  }

  const confirmPending = async () => {
    const action = pendingAction
    if (!action) return
    setPendingAction(null)
    await executeChangeMode(action.mod.id, action.nextMode)
  }

  const stateLabel = (st: ModuleLifecycle): string => {
    switch (st) {
      case 'active':
        return t('Active')
      case 'on-demand':
        return t('On-Demand')
      case 'disabled':
        return t('Disabled')
      case 'dormant':
        return t('Dormant')
      case 'faulted':
        return t('Faulted')
    }
  }

  const sourceLabel = (src: string): string => {
    if (src === 'builtin') return t('Built-in')
    if (src === 'dynamic') return t('Dynamic')
    return t('Third-party')
  }

  const reasonLabel = (reasonKey: AffectedTarget['reasonKey']): string => {
    switch (reasonKey) {
      case 'allowed_ips':
        return t('uses allowed_ips')
      case 'bandwidth':
        return t('uses bandwidth pacing')
      case 'random_subdomain':
        return t('uses random subdomain')
      case 'inspector_capture':
        return t('request capture will stop')
      case 'declared_tunnel':
        return t('active TCP/UDP tunnel')
      case 'pubsub_subscriber':
        return t('active pub/sub subscriber')
      case 'scaling_record':
        return t('armed autoscaling rule')
      case 'maintenance_flag':
        return t('active maintenance flag')
      case 'active_webhook':
        return t('active webhook')
      case 'inbox_entries':
        return t('stored webhook inbox entries')
      case 'cache_entries':
        return t('cached responses')
    }
  }

  const grouped = useMemo(() => {
    const map = new Map<string, ModuleView[]>()
    for (const mod of inventory?.modules ?? []) {
      const list = map.get(mod.category) ?? []
      list.push(mod)
      map.set(mod.category, list)
    }
    return Array.from(map.entries())
  }, [inventory])

  const counts = useMemo(() => {
    let active = 0
    let onDemand = 0
    let faulted = 0
    for (const m of inventory?.modules ?? []) {
      if (m.state === 'active') active += 1
      else if (m.state === 'on-demand') onDemand += 1
      else if (m.state === 'faulted') faulted += 1
    }
    return { active, onDemand, faulted }
  }, [inventory])

  const selectedMod = useMemo(
    () => (selectedId ? (inventory?.modules.find((m) => m.id === selectedId) ?? null) : null),
    [inventory, selectedId],
  )

  const selectedDependents = useMemo(() => {
    if (!selectedMod || !inventory) return []
    return inventory.modules
      .filter((m) => m.state === 'active' && m.requires.includes(selectedMod.id))
      .map((m) => m.id)
  }, [inventory, selectedMod])

  const hasDestructiveImpact =
    pendingAction != null &&
    (pendingAction.plan.willDisable.length > 0 ||
      pendingAction.plan.affectedDependents.length > 0 ||
      affectedTargets.length > 0)

  const builtinUiSummary = (id: string): string | null => {
    switch (id) {
      case 'tunnels':
        return t('Tunnels')
      case 'stats':
        return t('Breakdown')
      case 'topology':
        return t('Topology')
      case 'share-links':
        return t('Share Links')
      case 'maintenance':
        return t('Maintenance')
      case 'scaling':
        return t('Autoscaling')
      case 'webhooks':
        return `${t('Settings')} / ${t('Webhooks')}`
      case 'inbox':
        return `${t('Settings')} / ${t('Webhook Inbox')}`
      case 'pubsub':
        return `${t('Settings')} / ${t('Messages')}`
      case 'logging-audit':
        return `${t('Tools')} / ${t('Audit Log')}`
      case 'cache':
        return `${t('Server Health')} / ${t('Response cache')}`
      case 'uptime':
        return `${t('Clients')} / ${t('Uptime')}`
      case 'inspector':
        return t('Live Traffic')
      case 'auth-totp':
        return t('Two-factor auth')
      case 'auth-passkeys':
        return t('Passkeys')
      default:
        return null
    }
  }

  const uiSummary = (mod: ModuleView): string => {
    const parts: string[] = []
    if (mod.ui) {
      const label = translateModuleText(mod.ui.label, lang, mod.i18n, t)
      const area =
        mod.ui.placement === 'settings-pane'
          ? `${t('Settings')} / ${label}`
          : mod.ui.placement === 'tools-pane'
            ? `${t('Tools')} / ${label}`
            : label
      parts.push(`${area} (${mod.ui.kind})`)
    }
    for (const slot of mod.ui_slots ?? []) parts.push(`slot: ${slot.slot}`)
    if (parts.length > 0) return parts.join(', ')
    return builtinUiSummary(mod.id) ?? t('Background')
  }

  return (
    <section className="flex flex-col gap-5">
      <SectionHeader
        title={t('Modules')}
        description={t(
          'Enable, disable, or allow on-demand server modules without restarting the core server.',
        )}
      >
        {inventory && (
          <div className="flex flex-wrap items-center gap-1.5">
            <Badge variant="outline" className={cn('rounded-full tabular-nums', STATUS_TONE.active)}>
              {counts.active} {t('Active')}
            </Badge>
            {counts.onDemand > 0 && (
              <Badge
                variant="outline"
                className={cn('rounded-full tabular-nums', STATUS_TONE['on-demand'])}
              >
                {counts.onDemand} {t('On-Demand')}
              </Badge>
            )}
            {counts.faulted > 0 && (
              <Badge
                variant="outline"
                className={cn('rounded-full tabular-nums', STATUS_TONE.faulted)}
              >
                {counts.faulted} {t('Faulted')}
              </Badge>
            )}
          </div>
        )}
        <Button variant="outline" size="sm" onClick={() => void load()} disabled={loading}>
          <RefreshCwIcon className={loading ? 'size-3.5 animate-spin' : 'size-3.5'} />
          <span>{t('Refresh')}</span>
        </Button>
      </SectionHeader>

      {inventory && inventory.pending_requests.length > 0 && (
        <div className="flex flex-col gap-2 rounded-2xl border border-amber-500/35 bg-amber-500/10 p-3.5 text-xs">
          <div className="flex items-center gap-2 font-medium text-amber-700 dark:text-amber-300">
            <TriangleAlertIcon className="size-4 shrink-0" />
            <span>{t('Pending client module requests')}</span>
          </div>
          <p className="text-muted-foreground">
            {t(
              'Connected clients asked for modules that are not currently enabled or approved for on-demand activation.',
            )}
          </p>
          <div className="flex flex-col gap-1.5">
            {inventory.pending_requests.map((req) => (
              <div
                key={`${req.module_id}:${req.client}`}
                className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-amber-500/25 bg-background/60 px-3 py-2"
              >
                <div className="flex items-center gap-2">
                  <span className="font-mono font-semibold">{req.module_id}</span>
                  <span className="text-muted-foreground">({req.client})</span>
                  <Badge variant="outline">×{req.count}</Badge>
                </div>
                <div className="flex items-center gap-1.5">
                  <Button
                    size="xs"
                    variant="outline"
                    className="border-amber-500/35 bg-amber-500/10 text-amber-700 hover:bg-amber-500/20 dark:text-amber-300"
                    disabled={busyId === req.module_id}
                    onClick={() => void executeChangeMode(req.module_id, 'on-demand')}
                  >
                    {t('Allow On-Demand')}
                  </Button>
                  <Button
                    size="xs"
                    variant="outline"
                    className="border-emerald-500/35 bg-emerald-500/10 text-emerald-700 hover:bg-emerald-500/20 dark:text-emerald-300"
                    disabled={busyId === req.module_id}
                    onClick={() => void executeChangeMode(req.module_id, 'enabled')}
                  >
                    {t('Enable')}
                  </Button>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {!inventory && loading ? (
        <div className="flex flex-col gap-2">
          <Skeleton className="h-12 w-full rounded-2xl" />
          <Skeleton className="h-12 w-full rounded-2xl" />
          <Skeleton className="h-12 w-full rounded-2xl" />
          <Skeleton className="h-12 w-full rounded-2xl" />
        </div>
      ) : (
        <div className="flex flex-col gap-4">
          {grouped.map(([cat, list]) => {
            const catActive = list.filter((m) => m.state === 'active').length
            return (
              <div key={cat} className="flex flex-col gap-1.5">
                <div className="flex items-center justify-between px-1 text-xs text-muted-foreground">
                  <span className="font-medium">{formatCategory(cat)}</span>
                  <span className="tabular-nums">
                    {catActive} / {list.length}
                  </span>
                </div>
                <div className="divide-y divide-border overflow-hidden rounded-2xl border bg-background/40">
                  {list.map((mod) => {
                    const isBusy = busyId === mod.id
                    const isThirdParty = mod.source !== 'builtin' && mod.source !== 'dynamic'
                    return (
                      <div
                        key={mod.id}
                        className={cn(
                          'group flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5 transition-colors cursor-pointer',
                          mod.state === 'faulted'
                            ? 'bg-red-500/5 hover:bg-red-500/10'
                            : 'hover:bg-secondary/55',
                        )}
                        onClick={() => setSelectedId(mod.id)}
                        {...rowKeys(() => setSelectedId(mod.id))}
                      >
                        <div className="flex min-w-0 flex-1 items-start gap-2.5">
                          <span
                            className={cn('mt-1.5 size-2 shrink-0 rounded-full', STATUS_DOT[mod.state])}
                          />
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="font-mono text-xs font-semibold transition-colors group-hover:text-primary">
                                {mod.id}
                              </span>
                              {isThirdParty && (
                                <Badge variant="outline" className="rounded-md px-1.5 py-0 text-[11px]">
                                  {t('Third-party')}
                                </Badge>
                              )}
                              {mod.fault && (
                                <Badge
                                  variant="outline"
                                  className={cn('rounded-md px-1.5 py-0 text-[11px]', STATUS_TONE.faulted)}
                                >
                                  {t('Load error')}
                                </Badge>
                              )}
                            </div>
                            <p className="mt-0.5 truncate text-xs text-muted-foreground">
                              {translateModuleText(mod.description, lang, mod.i18n, t)}
                            </p>
                          </div>
                        </div>

                        <div
                          className="flex shrink-0 items-center gap-2"
                          onClick={(e) => e.stopPropagation()}
                          onKeyDown={(e) => e.stopPropagation()}
                        >
                          <div className="inline-flex rounded-xl border bg-background/65 p-0.5 text-xs">
                            <button
                              type="button"
                              disabled={isBusy}
                              onClick={() => requestModeChange(mod, 'enabled')}
                              className={cn(
                                'cursor-pointer rounded-lg border px-2.5 py-1 font-medium transition-colors disabled:opacity-50',
                                mod.state === 'active' ? SEG_ACTIVE : SEG_IDLE,
                              )}
                            >
                              {t('Enabled')}
                            </button>
                            <button
                              type="button"
                              disabled={isBusy}
                              onClick={() => requestModeChange(mod, 'on-demand')}
                              className={cn(
                                'cursor-pointer rounded-lg border px-2.5 py-1 font-medium transition-colors disabled:opacity-50',
                                mod.state === 'on-demand' ? SEG_ONDEMAND : SEG_IDLE,
                              )}
                            >
                              {t('On-Demand')}
                            </button>
                            <button
                              type="button"
                              disabled={isBusy}
                              onClick={() => requestModeChange(mod, 'disabled')}
                              className={cn(
                                'cursor-pointer rounded-lg border px-2.5 py-1 font-medium transition-colors disabled:opacity-50',
                                mod.state === 'disabled' ? SEG_DISABLED : SEG_IDLE,
                              )}
                            >
                              {t('Disabled')}
                            </button>
                          </div>
                          <ChevronRightIcon className="pointer-events-none size-3.5 text-muted-foreground/50 transition-all group-hover:translate-x-0.5 group-hover:text-foreground" />
                        </div>
                      </div>
                    )
                  })}
                </div>
              </div>
            )
          })}
        </div>
      )}

      {/* Right-hand glass detail sheet */}
      <Sheet
        open={selectedMod !== null}
        onOpenChange={(open) => {
          if (!open) setSelectedId(null)
        }}
      >
        <SheetContent className="glass-surface bg-popover/80 p-0 sm:max-w-md">
          {selectedMod && (
            <>
              <SheetHeader className="border-b pr-14">
                <SheetTitle className="flex items-center gap-2">
                  <span className="font-mono">{selectedMod.id}</span>
                  <span className="font-mono text-xs font-normal text-muted-foreground">
                    v{selectedMod.version}
                  </span>
                </SheetTitle>
                <SheetDescription className="text-xs leading-relaxed">
                  {translateModuleText(selectedMod.description, lang, selectedMod.i18n, t)}
                </SheetDescription>
              </SheetHeader>

              <div className="flex flex-1 flex-col gap-5 overflow-y-auto p-6 text-xs">
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge
                    variant="outline"
                    className={cn('gap-1.5 rounded-full px-2.5 py-0.5', STATUS_TONE[selectedMod.state])}
                  >
                    <span className={cn('size-1.5 rounded-full', STATUS_DOT[selectedMod.state])} />
                    {stateLabel(selectedMod.state)}
                  </Badge>
                  <Badge variant="outline" className="rounded-full px-2.5 py-0.5">
                    {formatCategory(selectedMod.category)}
                  </Badge>
                  <Badge variant="outline" className="rounded-full px-2.5 py-0.5 text-muted-foreground">
                    {sourceLabel(selectedMod.source)}
                  </Badge>
                  {selectedMod.tier === 'default-enabled' && (
                    <Badge variant="outline" className="rounded-full px-2.5 py-0.5 text-muted-foreground">
                      {t('Default')}
                    </Badge>
                  )}
                </div>

                {selectedMod.fault && (
                  <div className="flex flex-col gap-1.5 rounded-2xl border border-red-500/35 bg-red-500/12 p-3.5 text-red-700 dark:text-red-300">
                    <div className="flex items-center gap-2 font-semibold">
                      <CircleAlertIcon className="size-4 shrink-0" />
                      <span>{t('Load error')}</span>
                    </div>
                    <div className="break-all font-mono">{selectedMod.fault}</div>
                  </div>
                )}

                <div className="flex flex-col gap-2">
                  <span className="font-semibold">{t('Mode')}</span>
                  <div className="grid grid-cols-3 gap-1 rounded-2xl border bg-background/55 p-1">
                    <button
                      type="button"
                      disabled={busyId === selectedMod.id}
                      onClick={() => {
                        setSelectedId(null)
                        requestModeChange(selectedMod, 'enabled')
                      }}
                      className={cn(
                        'cursor-pointer rounded-xl border py-1.5 font-medium transition-colors disabled:opacity-50',
                        selectedMod.state === 'active' ? SEG_ACTIVE : SEG_IDLE,
                      )}
                    >
                      {t('Enabled')}
                    </button>
                    <button
                      type="button"
                      disabled={busyId === selectedMod.id}
                      onClick={() => {
                        setSelectedId(null)
                        requestModeChange(selectedMod, 'on-demand')
                      }}
                      className={cn(
                        'cursor-pointer rounded-xl border py-1.5 font-medium transition-colors disabled:opacity-50',
                        selectedMod.state === 'on-demand' ? SEG_ONDEMAND : SEG_IDLE,
                      )}
                    >
                      {t('On-Demand')}
                    </button>
                    <button
                      type="button"
                      disabled={busyId === selectedMod.id}
                      onClick={() => {
                        setSelectedId(null)
                        requestModeChange(selectedMod, 'disabled')
                      }}
                      className={cn(
                        'cursor-pointer rounded-xl border py-1.5 font-medium transition-colors disabled:opacity-50',
                        selectedMod.state === 'disabled' ? SEG_DISABLED : SEG_IDLE,
                      )}
                    >
                      {t('Disabled')}
                    </button>
                  </div>
                </div>

                <div className="divide-y divide-border rounded-2xl border bg-background/45">
                  <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                    <span className="text-muted-foreground">{t('Requires')}</span>
                    <span className="font-mono">
                      {selectedMod.requires.length > 0 ? selectedMod.requires.join(', ') : t('None')}
                    </span>
                  </div>
                  <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                    <span className="text-muted-foreground">{t('Active dependents')}</span>
                    <span className="font-mono">
                      {selectedDependents.length > 0 ? selectedDependents.join(', ') : t('None')}
                    </span>
                  </div>
                  <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                    <span className="text-muted-foreground">{t('Dashboard UI')}</span>
                    <span className="font-mono">{uiSummary(selectedMod)}</span>
                  </div>
                  {selectedMod.i18n && Object.keys(selectedMod.i18n).length > 0 && (
                    <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
                      <span className="text-muted-foreground">{t('Languages')}</span>
                      <span className="font-mono">{Object.keys(selectedMod.i18n).join(', ')}</span>
                    </div>
                  )}
                  {selectedMod.path && (
                    <div className="flex flex-col gap-1 px-3.5 py-2.5">
                      <span className="text-muted-foreground">{t('Library path')}</span>
                      <span className="break-all font-mono">{selectedMod.path}</span>
                    </div>
                  )}
                  {selectedMod.sha256 && (
                    <div className="flex flex-col gap-1 px-3.5 py-2.5">
                      <span className="text-muted-foreground">SHA-256</span>
                      <span className="break-all font-mono">{selectedMod.sha256}</span>
                    </div>
                  )}
                </div>
              </div>

              <SheetFooter className="border-t bg-background/40 px-6 py-3.5">
                <span className="text-xs text-muted-foreground">
                  {selectedMod.state === 'active'
                    ? t('Module is loaded and active on this server.')
                    : t('Inactive modules appear only on this page until loaded.')}
                </span>
              </SheetFooter>
            </>
          )}
        </SheetContent>
      </Sheet>

      {/* Live impact confirmation dialog */}
      <AlertDialog
        open={pendingAction !== null}
        onOpenChange={(open) => {
          if (!open) setPendingAction(null)
        }}
      >
        <AlertDialogContent className="sm:max-w-lg">
          {pendingAction && (
            <>
              <AlertDialogHeader>
                <AlertDialogTitle className="flex items-center gap-2">
                  <ShieldAlertIcon className="size-5 shrink-0 text-amber-500" />
                  <span>
                    {pendingAction.nextMode === 'disabled'
                      ? t('Disable module {id}?', { id: pendingAction.mod.id })
                      : t('Switch {id} to on-demand?', { id: pendingAction.mod.id })}
                  </span>
                </AlertDialogTitle>
                <AlertDialogDescription>
                  {t('Review the live impact before changing this module state.')}
                </AlertDialogDescription>
              </AlertDialogHeader>

              <div className="flex max-h-72 flex-col gap-3 overflow-y-auto pr-1 text-xs">
                {pendingAction.plan.willDisable.length > 0 && (
                  <div className="rounded-2xl border border-red-500/35 bg-red-500/10 p-3">
                    <div className="mb-1.5 font-medium text-red-700 dark:text-red-300">
                      {t('Modules that will be disabled ({count})', {
                        count: pendingAction.plan.willDisable.length,
                      })}
                    </div>
                    <div className="flex flex-wrap gap-1">
                      {pendingAction.plan.willDisable.map((id) => (
                        <Badge
                          key={id}
                          variant="outline"
                          className="border-red-500/35 bg-red-500/10 font-mono text-[11px] text-red-700 dark:text-red-300"
                        >
                          {id}
                        </Badge>
                      ))}
                    </div>
                  </div>
                )}

                {pendingAction.plan.affectedDependents.length > 0 && (
                  <div className="rounded-2xl border border-amber-500/35 bg-amber-500/10 p-3">
                    <div className="mb-1.5 font-medium text-amber-700 dark:text-amber-300">
                      {t('Active modules depending on this module')}
                    </div>
                    <div className="flex flex-wrap gap-1">
                      {pendingAction.plan.affectedDependents.map((id) => (
                        <Badge
                          key={id}
                          variant="outline"
                          className="border-amber-500/35 bg-amber-500/10 font-mono text-[11px] text-amber-700 dark:text-amber-300"
                        >
                          {id}
                        </Badge>
                      ))}
                    </div>
                  </div>
                )}

                <div
                  className={cn(
                    'rounded-2xl border p-3',
                    affectedTargets.length > 0
                      ? 'border-amber-500/35 bg-amber-500/10'
                      : 'border-border bg-secondary/40',
                  )}
                >
                  <div className="mb-1.5 flex items-center justify-between gap-2 font-medium">
                    <span className="flex items-center gap-1.5">
                      {affectedTargets.length > 0 ? (
                        <TriangleAlertIcon className="size-3.5 text-amber-500" />
                      ) : (
                        <CheckCircle2Icon className="size-3.5 text-emerald-500" />
                      )}
                      <span>{t('Live client impact')}</span>
                    </span>
                    {!checkingImpact && (
                      <span className="text-[11px] font-normal text-muted-foreground">
                        {t('{count} connected', { count: connectedClients })}
                      </span>
                    )}
                  </div>

                  {checkingImpact ? (
                    <p className="text-muted-foreground">{t('Checking connected clients…')}</p>
                  ) : affectedTargets.length > 0 ? (
                    <ul className="flex flex-col gap-1.5">
                      {affectedTargets.map((item) => (
                        <li
                          key={`${item.moduleId}:${item.reasonKey}:${item.target}`}
                          className="flex flex-wrap items-center justify-between gap-1 rounded-xl border bg-background/75 px-2.5 py-1.5"
                        >
                          <span className="font-mono font-medium">{item.target}</span>
                          <span className="flex items-center gap-1.5 text-muted-foreground">
                            <span>{reasonLabel(item.reasonKey)}</span>
                            {item.detail && <code className="font-mono">({item.detail})</code>}
                            <Badge variant="outline" className="font-mono text-[10px]">
                              {item.moduleId}
                            </Badge>
                          </span>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    <p className="text-muted-foreground">
                      {t(
                        'No active clients appear to be affected right now. Confirm to apply this change anyway.',
                      )}
                    </p>
                  )}
                </div>
              </div>

              <AlertDialogFooter>
                <AlertDialogCancel>{t('Cancel')}</AlertDialogCancel>
                <AlertDialogAction
                  variant={hasDestructiveImpact ? 'destructive' : 'default'}
                  disabled={checkingImpact}
                  onClick={() => void confirmPending()}
                >
                  {pendingAction.nextMode === 'disabled'
                    ? t('Disable {id}', { id: pendingAction.mod.id })
                    : t('Confirm')}
                </AlertDialogAction>
              </AlertDialogFooter>
            </>
          )}
        </AlertDialogContent>
      </AlertDialog>
    </section>
  )
}

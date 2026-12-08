import {
  BlocksIcon,
  CheckCircle2Icon,
  PackageIcon,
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
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { useI18n } from '@/i18n'
import {
  api,
  type MetaPackView,
  type ModuleLifecycle,
  type ModuleMode,
  type ModulesInventory,
  type ModuleView,
} from '@/lib/api'
import { useCapabilities } from '@/lib/capabilities'
import { translateModuleText } from '@/lib/moduleI18n'
import {
  computeAffectedTargets,
  computePackDiff,
  computeSingleModuleDiff,
  type AffectedTarget,
  type LiveImpactSnapshot,
  type ModuleChangePlan,
} from '@/lib/moduleImpact'
import { cn } from '@/lib/utils'

const STATE_STYLES: Record<ModuleLifecycle, string> = {
  active: 'border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-400',
  'on-demand': 'border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-400',
  disabled: 'border-muted-foreground/20 bg-muted text-muted-foreground',
  dormant: 'border-sky-500/30 bg-sky-500/10 text-sky-700 dark:text-sky-400',
  faulted: 'border-red-500/30 bg-red-500/10 text-red-700 dark:text-red-400',
}

type PendingAction =
  | { kind: 'pack'; pack: MetaPackView; plan: ModuleChangePlan }
  | { kind: 'single'; mod: ModuleView; nextMode: ModuleMode; plan: ModuleChangePlan }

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

export function ModulesSection() {
  const { lang, t } = useI18n()
  const { refresh: refreshCapabilities } = useCapabilities()
  const [inventory, setInventory] = useState<ModulesInventory | null>(null)
  const [loading, setLoading] = useState(true)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [query, setQuery] = useState('')
  const [category, setCategory] = useState<string>('all')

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

  const executeApplyPack = async (pack: MetaPackView) => {
    setBusyId(pack.name)
    try {
      const current = await api.settings()
      const prev = (current.settings.modules ?? {}) as Record<string, unknown>
      const next = {
        ...current.settings,
        modules: {
          ...prev,
          enabled: [pack.name],
          disabled: pack.name === '@minimal-prod' ? ['tunnels', 'inspector', 'stats', 'topology'] : [],
        },
      }
      await api.updateSettings(next)
      toast.success(t('Applied module pack {pack}', { pack: pack.name }))
      await load()
      refreshCapabilities()
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e))
    } finally {
      setBusyId(null)
    }
  }

  const requestPackApply = (pack: MetaPackView) => {
    if (!inventory) return
    const plan = computePackDiff(inventory, pack)
    openConfirmation({ kind: 'pack', pack, plan })
  }

  const requestModeChange = (mod: ModuleView, nextMode: ModuleMode) => {
    if (!inventory) return
    // Ignore clicking the button that already matches the current state.
    if (
      (nextMode === 'enabled' && mod.state === 'active') ||
      (nextMode === 'on-demand' && mod.state === 'on-demand') ||
      (nextMode === 'disabled' && mod.state === 'disabled')
    ) {
      return
    }
    const plan = computeSingleModuleDiff(inventory, mod, nextMode)
    // Enabling an inactive module is non-destructive; turning off an active one asks for confirmation.
    if (nextMode === 'enabled') {
      void executeChangeMode(mod.id, nextMode)
      return
    }
    openConfirmation({ kind: 'single', mod, nextMode, plan })
  }

  const confirmPending = async () => {
    const action = pendingAction
    if (!action) return
    setPendingAction(null)
    if (action.kind === 'pack') {
      await executeApplyPack(action.pack)
    } else {
      await executeChangeMode(action.mod.id, action.nextMode)
    }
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

  const categories = useMemo(() => {
    const set = new Set<string>()
    for (const m of inventory?.modules ?? []) set.add(m.category)
    return ['all', ...Array.from(set)]
  }, [inventory])

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase()
    return (inventory?.modules ?? []).filter((m) => {
      if (category !== 'all' && m.category !== category) return false
      if (!q) return true
      return (
        m.id.toLowerCase().includes(q) ||
        m.description.toLowerCase().includes(q) ||
        m.category.toLowerCase().includes(q)
      )
    })
  }, [inventory, query, category])

  const activeCount = useMemo(
    () => (inventory?.modules ?? []).filter((m) => m.state === 'active').length,
    [inventory],
  )

  const hasDestructiveImpact =
    pendingAction != null &&
    (pendingAction.plan.willDisable.length > 0 ||
      pendingAction.plan.affectedDependents.length > 0 ||
      affectedTargets.length > 0)

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h3 className="flex items-center gap-2 text-base font-semibold">
            <BlocksIcon className="size-4" />
            <span>{t('Modules')}</span>
            {inventory && (
              <Badge variant="outline">
                {activeCount} / {inventory.modules.length} {t('Active')}
              </Badge>
            )}
          </h3>
          <p className="text-xs text-muted-foreground">
            {t('Enable, disable, or allow on-demand server modules without restarting the core server.')}
          </p>
        </div>
        <Button variant="outline" size="sm" onClick={() => void load()} disabled={loading}>
          <RefreshCwIcon className={loading ? 'size-3.5 animate-spin' : 'size-3.5'} />
          <span>{t('Refresh')}</span>
        </Button>
      </div>

      {inventory && inventory.pending_requests.length > 0 && (
        <Card className="border-amber-500/40 bg-amber-500/5">
          <CardHeader className="pb-2">
            <CardTitle className="flex items-center gap-2 text-sm text-amber-700 dark:text-amber-400">
              <TriangleAlertIcon className="size-4" />
              <span>{t('Pending client module requests')}</span>
            </CardTitle>
            <CardDescription>
              {t('Connected clients asked for modules that are not currently enabled or approved for on-demand activation.')}
            </CardDescription>
          </CardHeader>
          <CardContent className="flex flex-col gap-2">
            {inventory.pending_requests.map((req) => (
              <div
                key={`${req.module_id}:${req.client}`}
                className="flex flex-wrap items-center justify-between gap-2 rounded-lg border bg-background px-3 py-2 text-xs"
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
                    disabled={busyId === req.module_id}
                    onClick={() => void executeChangeMode(req.module_id, 'on-demand')}
                  >
                    {t('Allow On-Demand')}
                  </Button>
                  <Button
                    size="xs"
                    disabled={busyId === req.module_id}
                    onClick={() => void executeChangeMode(req.module_id, 'enabled')}
                  >
                    {t('Enable')}
                  </Button>
                </div>
              </div>
            ))}
          </CardContent>
        </Card>
      )}

      {inventory && inventory.meta_packs.length > 0 && (
        <Card>
          <CardHeader className="pb-2">
            <CardTitle className="flex items-center gap-2 text-sm">
              <PackageIcon className="size-4" />
              <span>{t('Module Packs')}</span>
            </CardTitle>
            <CardDescription>
              {t('Apply a curated bundle of modules in one step.')}
            </CardDescription>
          </CardHeader>
          <CardContent className="grid gap-2 sm:grid-cols-2">
            {inventory.meta_packs.map((pack) => (
              <div
                key={pack.name}
                className="flex items-center justify-between gap-2 rounded-lg border px-3 py-2"
              >
                <div className="min-w-0">
                  <div className="font-mono text-xs font-semibold">{pack.name}</div>
                  <div className="truncate text-xs text-muted-foreground">{pack.description}</div>
                </div>
                <Button
                  size="xs"
                  variant="outline"
                  disabled={busyId === pack.name}
                  onClick={() => requestPackApply(pack)}
                >
                  {t('Apply')}
                </Button>
              </div>
            ))}
          </CardContent>
        </Card>
      )}

      <div className="flex flex-wrap items-center gap-2">
        <Input
          className="max-w-xs"
          placeholder={t('Filter modules…')}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <div className="flex flex-wrap gap-1">
          {categories.map((cat) => (
            <Button
              key={cat}
              size="xs"
              variant={category === cat ? 'default' : 'outline'}
              onClick={() => setCategory(cat)}
            >
              {cat === 'all' ? t('All') : cat}
            </Button>
          ))}
        </div>
      </div>

      <div className="grid gap-3 md:grid-cols-2">
        {filtered.map((mod) => {
          const isBusy = busyId === mod.id
          return (
            <Card key={mod.id} className="flex flex-col justify-between">
              <CardHeader className="pb-2">
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <CardTitle className="flex flex-wrap items-center gap-1.5 text-sm">
                      <span className="font-mono">{mod.id}</span>
                      <span className="font-mono text-xs font-normal text-muted-foreground">
                        v{mod.version}
                      </span>
                    </CardTitle>
                    <CardDescription className="mt-1 text-xs">
                      {translateModuleText(mod.description, lang, mod.i18n, t)}
                    </CardDescription>
                  </div>
                  <Badge variant="outline" className={cn('shrink-0 capitalize', STATE_STYLES[mod.state])}>
                    {mod.state}
                  </Badge>
                </div>
              </CardHeader>
              <CardContent className="flex flex-col gap-2 pt-0">
                <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                  <Badge variant="secondary" className="text-[10px]">
                    {mod.category}
                  </Badge>
                  {mod.tier === 'default-enabled' && (
                    <Badge variant="outline" className="text-[10px]">
                      {t('Default')}
                    </Badge>
                  )}
                  {mod.source === 'dynamic' && (
                    <Badge variant="outline" className="text-[10px]">
                      {t('Dynamic')}
                    </Badge>
                  )}
                  {mod.source !== 'official' && mod.source !== 'built-in' && (
                    <Badge variant="outline" className="text-[10px]">
                      {t('Third-party')}
                    </Badge>
                  )}
                  {mod.requires.length > 0 && (
                    <span>
                      {t('Requires')}: <code className="font-mono">{mod.requires.join(', ')}</code>
                    </span>
                  )}
                </div>
                {mod.fault && (
                  <div className="rounded-md border border-red-500/30 bg-red-500/10 px-2 py-1 font-mono text-[11px] text-red-600 dark:text-red-400">
                    {mod.fault}
                  </div>
                )}
                <div className="mt-1 flex items-center gap-1">
                  <Button
                    size="xs"
                    variant={mod.state === 'active' ? 'default' : 'outline'}
                    disabled={isBusy}
                    onClick={() => requestModeChange(mod, 'enabled')}
                  >
                    {t('Enabled')}
                  </Button>
                  <Button
                    size="xs"
                    variant={mod.state === 'on-demand' ? 'default' : 'outline'}
                    disabled={isBusy}
                    onClick={() => requestModeChange(mod, 'on-demand')}
                  >
                    {t('On-Demand')}
                  </Button>
                  <Button
                    size="xs"
                    variant={mod.state === 'disabled' ? 'default' : 'outline'}
                    disabled={isBusy}
                    onClick={() => requestModeChange(mod, 'disabled')}
                  >
                    {t('Disabled')}
                  </Button>
                </div>
              </CardContent>
            </Card>
          )
        })}
      </div>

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
                  {hasDestructiveImpact ? (
                    <ShieldAlertIcon className="size-5 shrink-0 text-amber-500" />
                  ) : (
                    <PackageIcon className="size-5 shrink-0 text-primary" />
                  )}
                  <span>
                    {pendingAction.kind === 'pack'
                      ? t('Apply module pack {pack}?', { pack: pendingAction.pack.name })
                      : pendingAction.nextMode === 'disabled'
                        ? t('Disable module {id}?', { id: pendingAction.mod.id })
                        : t('Switch {id} to on-demand?', { id: pendingAction.mod.id })}
                  </span>
                </AlertDialogTitle>
                <AlertDialogDescription>
                  {pendingAction.kind === 'pack'
                    ? t('Review which modules will be disabled or enabled before applying this pack.')
                    : t('Review the live impact before changing this module state.')}
                </AlertDialogDescription>
              </AlertDialogHeader>

              <div className="flex max-h-72 flex-col gap-3 overflow-y-auto pr-1 text-xs">
                {pendingAction.plan.willDisable.length > 0 && (
                  <div className="rounded-lg border border-red-500/30 bg-red-500/5 p-3">
                    <div className="mb-1.5 font-medium text-red-700 dark:text-red-400">
                      {t('Modules that will be disabled ({count})', {
                        count: pendingAction.plan.willDisable.length,
                      })}
                    </div>
                    <div className="flex flex-wrap gap-1">
                      {pendingAction.plan.willDisable.map((id) => (
                        <Badge
                          key={id}
                          variant="outline"
                          className="border-red-500/30 bg-red-500/10 font-mono text-[11px] text-red-700 dark:text-red-300"
                        >
                          {id}
                        </Badge>
                      ))}
                    </div>
                  </div>
                )}

                {pendingAction.plan.affectedDependents.length > 0 && (
                  <div className="rounded-lg border border-amber-500/40 bg-amber-500/10 p-3">
                    <div className="mb-1.5 font-medium text-amber-700 dark:text-amber-300">
                      {t('Active modules depending on this module')}
                    </div>
                    <div className="flex flex-wrap gap-1">
                      {pendingAction.plan.affectedDependents.map((id) => (
                        <Badge
                          key={id}
                          variant="outline"
                          className="border-amber-500/40 font-mono text-[11px]"
                        >
                          {id}
                        </Badge>
                      ))}
                    </div>
                  </div>
                )}

                {pendingAction.plan.willEnable.length > 0 && (
                  <div className="rounded-lg border border-emerald-500/30 bg-emerald-500/5 p-3">
                    <div className="mb-1.5 font-medium text-emerald-700 dark:text-emerald-400">
                      {t('Modules that will be enabled ({count})', {
                        count: pendingAction.plan.willEnable.length,
                      })}
                    </div>
                    <div className="flex flex-wrap gap-1">
                      {pendingAction.plan.willEnable.map((id) => (
                        <Badge
                          key={id}
                          variant="outline"
                          className="border-emerald-500/30 bg-emerald-500/10 font-mono text-[11px] text-emerald-700 dark:text-emerald-300"
                        >
                          {id}
                        </Badge>
                      ))}
                    </div>
                  </div>
                )}

                {pendingAction.plan.willDisable.length === 0 &&
                  pendingAction.plan.willEnable.length === 0 && (
                    <div className="rounded-lg border bg-muted/40 p-3 text-muted-foreground">
                      {t('No module states will change compared to the current configuration.')}
                    </div>
                  )}

                <div
                  className={cn(
                    'rounded-lg border p-3',
                    affectedTargets.length > 0
                      ? 'border-amber-500/40 bg-amber-500/5'
                      : 'bg-muted/30',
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
                          className="flex flex-wrap items-center justify-between gap-1 rounded border bg-background/80 px-2 py-1"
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
                      {t('No active clients appear to be affected right now. Confirm to apply this change anyway.')}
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
                  {pendingAction.kind === 'pack'
                    ? t('Apply {pack}', { pack: pendingAction.pack.name })
                    : pendingAction.nextMode === 'disabled'
                      ? t('Disable {id}', { id: pendingAction.mod.id })
                      : t('Confirm')}
                </AlertDialogAction>
              </AlertDialogFooter>
            </>
          )}
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}

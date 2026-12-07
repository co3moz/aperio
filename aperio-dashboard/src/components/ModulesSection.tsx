import { BlocksIcon, PackageIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react'
import { useCallback, useEffect, useMemo, useState } from 'react'
import { toast } from 'sonner'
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
} from '@/lib/api'
import { useCapabilities } from '@/lib/capabilities'
import { cn } from '@/lib/utils'

const STATE_STYLES: Record<ModuleLifecycle, string> = {
  active: 'border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-400',
  'on-demand': 'border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-400',
  disabled: 'border-muted-foreground/20 bg-muted text-muted-foreground',
  dormant: 'border-sky-500/30 bg-sky-500/10 text-sky-700 dark:text-sky-400',
  faulted: 'border-red-500/30 bg-red-500/10 text-red-700 dark:text-red-400',
}

export function ModulesSection() {
  const { t } = useI18n()
  const { refresh: refreshCapabilities } = useCapabilities()
  const [inventory, setInventory] = useState<ModulesInventory | null>(null)
  const [loading, setLoading] = useState(true)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [query, setQuery] = useState('')
  const [category, setCategory] = useState<string>('all')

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

  const changeMode = async (id: string, mode: ModuleMode) => {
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

  const applyPack = async (pack: MetaPackView) => {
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
                    onClick={() => void changeMode(req.module_id, 'on-demand')}
                  >
                    {t('Allow On-Demand')}
                  </Button>
                  <Button
                    size="xs"
                    disabled={busyId === req.module_id}
                    onClick={() => void changeMode(req.module_id, 'enabled')}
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
                  onClick={() => void applyPack(pack)}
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
                    <CardDescription className="mt-1 text-xs">{mod.description}</CardDescription>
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
                    onClick={() => void changeMode(mod.id, 'enabled')}
                  >
                    {t('Enabled')}
                  </Button>
                  <Button
                    size="xs"
                    variant={mod.state === 'on-demand' ? 'default' : 'outline'}
                    disabled={isBusy}
                    onClick={() => void changeMode(mod.id, 'on-demand')}
                  >
                    {t('On-Demand')}
                  </Button>
                  <Button
                    size="xs"
                    variant={mod.state === 'disabled' ? 'default' : 'outline'}
                    disabled={isBusy}
                    onClick={() => void changeMode(mod.id, 'disabled')}
                  >
                    {t('Disabled')}
                  </Button>
                </div>
              </CardContent>
            </Card>
          )
        })}
      </div>
    </div>
  )
}

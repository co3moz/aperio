import { DatabaseIcon, HardDriveIcon, MemoryStickIcon, Trash2Icon } from 'lucide-react'
import { toast } from 'sonner'
import { SectionHeader } from './shared'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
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
import { useStream } from '@/hooks/useStream'
import { api, type CacheStats, type CacheTierStats } from '@/lib/api'
import { useI18n } from '@/i18n'
import { formatCount } from '@/lib/format'
import { useHasRole } from '@/lib/session'

function bytes(n: number): string {
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`
}

// Two-tier response-cache occupancy (memory + persistent disk) and hit rate,
// with per-tier and full purge controls.
export function CacheStatsSection() {
  const { t } = useI18n()
  const isAdmin = useHasRole('admin')
  const { data, refresh } = useStream<CacheStats>('cache_stats', () => api.cacheStats(), 15000)

  const purgeTier = async (tier: 'all' | 'memory' | 'persistent') => {
    try {
      const res = await api.purgeCache(tier === 'all' ? {} : { tier })
      refresh()
      toast.success(t('Purged {n} cache entries', { n: res.removed }))
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e))
    }
  }

  const tiles: [string, string][] = data
    ? [
        [t('Entries'), formatCount(data.entries)],
        [t('Size'), bytes(data.bytes)],
        [t('Hit ratio'), `${(data.hit_ratio * 100).toFixed(1)}%`],
        [t('Hits / misses'), `${formatCount(data.hits)} / ${formatCount(data.misses)}`],
      ]
    : []

  const renderTier = (
    title: string,
    tier: 'memory' | 'persistent',
    stats: CacheTierStats | null | undefined,
    icon: React.ReactNode,
  ) => {
    const active = stats && stats.enabled !== false
    return (
      <div className="rounded-md border p-3">
        <div className="mb-2 flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5 text-sm font-medium">
            {icon}
            <span>{title}</span>
          </div>
          {isAdmin && active && (
            <Button size="sm" variant="ghost" onClick={() => void purgeTier(tier)}>
              <Trash2Icon className="size-3.5" /> {t('Purge tier')}
            </Button>
          )}
        </div>
        {!active ? (
          <p className="text-xs text-muted-foreground">{t('Disabled')}</p>
        ) : (
          <div className="grid grid-cols-2 gap-2 text-xs sm:grid-cols-4">
            <div>
              <div className="text-muted-foreground">{t('Entries')}</div>
              <div className="font-semibold tabular-nums">{formatCount(stats.entries)}</div>
            </div>
            <div>
              <div className="text-muted-foreground">{t('Size')}</div>
              <div className="font-semibold tabular-nums">{bytes(stats.bytes)}</div>
            </div>
            <div>
              <div className="text-muted-foreground">{t('Hit ratio')}</div>
              <div className="font-semibold tabular-nums">{`${(stats.hit_ratio * 100).toFixed(1)}%`}</div>
            </div>
            <div>
              <div className="text-muted-foreground">{t('Revalidated (304)')}</div>
              <div className="font-semibold tabular-nums">{formatCount(stats.revalidated)}</div>
            </div>
          </div>
        )}
      </div>
    )
  }

  return (
    <Card className="p-4">
      <SectionHeader
        title={t('Response cache')}
        description={t('Server-side GET cache occupancy and hit rate.')}
      >
        {isAdmin && (
          <AlertDialog>
            <AlertDialogTrigger render={<Button size="sm" variant="outline" />}>
              <Trash2Icon /> {t('Purge all')}
            </AlertDialogTrigger>
            <AlertDialogContent>
              <AlertDialogHeader>
                <AlertDialogTitle>{t('Purge the whole response cache?')}</AlertDialogTitle>
                <AlertDialogDescription>
                  {t('Every cached response is dropped and the next request for each reaches its backend again.')}
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>{t('Cancel')}</AlertDialogCancel>
                <AlertDialogAction
                  className="bg-destructive/10 text-destructive hover:bg-destructive/20"
                  onClick={() => void purgeTier('all')}
                >
                  {t('Purge all')}
                </AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
        )}
      </SectionHeader>
      {!data ? (
        <p className="text-sm text-muted-foreground">
          <DatabaseIcon className="mr-1 inline size-4" />
          {t('No cache data yet')}
        </p>
      ) : (
        <div className="space-y-3">
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
            {tiles.map(([label, value]) => (
              <div key={label} className="rounded-md border p-3">
                <div className="text-xs text-muted-foreground">{label}</div>
                <div className="text-lg font-semibold tabular-nums">{value}</div>
              </div>
            ))}
          </div>
          {(data.memory || data.persistent !== undefined) && (
            <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
              {renderTier(
                t('Memory tier'),
                'memory',
                data.memory,
                <MemoryStickIcon className="size-4 text-muted-foreground" />,
              )}
              {renderTier(
                t('Persistent disk tier'),
                'persistent',
                data.persistent,
                <HardDriveIcon className="size-4 text-muted-foreground" />,
              )}
            </div>
          )}
        </div>
      )}
    </Card>
  )
}

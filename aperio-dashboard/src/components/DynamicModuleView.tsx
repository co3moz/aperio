import { RefreshCwIcon } from 'lucide-react'
import { useCallback, useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useI18n } from '@/i18n'
import { api, type ModuleRowAction, type ModuleUiSlotSpec, type ModuleUiSpec } from '@/lib/api'
import { useCapabilities } from '@/lib/capabilities'

type RowRecord = Record<string, unknown>

function formatCell(value: unknown, kind?: string): string {
  if (value === null || value === undefined) return ''
  if (kind === 'timestamp' && typeof value === 'number') {
    const ms = value < 1e12 ? value * 1000 : value
    return new Date(ms).toLocaleString()
  }
  if (typeof value === 'object') return JSON.stringify(value)
  return String(value)
}

/**
 * Layer 1 (zero-JS): renders a module-declared `table-detail` view directly
 * using the dashboard's native UI primitives.
 */
function DeclarativeTableView({
  moduleId,
  page,
}: {
  moduleId: string
  page: ModuleUiSpec
}) {
  const { t } = useI18n()
  const [rows, setRows] = useState<RowRecord[]>([])
  const [selected, setSelected] = useState<RowRecord | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const endpoint = page.view?.list_endpoint ?? '/'

  const load = useCallback(async () => {
    setLoading(true)
    setError(null)
    try {
      const data = await api.moduleRequest<unknown>(moduleId, endpoint)
      const list = Array.isArray(data)
        ? (data as RowRecord[])
        : data && typeof data === 'object' && Array.isArray((data as { items?: unknown }).items)
          ? ((data as { items: RowRecord[] }).items)
          : []
      setRows(list)
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setLoading(false)
    }
  }, [moduleId, endpoint])

  useEffect(() => {
    void load()
  }, [load])

  const runAction = async (action: ModuleRowAction, row: RowRecord) => {
    const rowId = row.id !== undefined ? String(row.id) : ''
    const path = action.endpoint.replace('{id}', encodeURIComponent(rowId))
    try {
      await api.moduleRequest(moduleId, path, { method: action.method || 'POST' })
      toast.success(action.label)
      void load()
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e))
    }
  }

  const columns = page.view?.columns ?? []
  const actions = page.view?.row_actions ?? []

  return (
    <div className="flex flex-col gap-4">
      <Card>
        <CardHeader className="flex flex-row items-center justify-between gap-2">
          <div>
            <CardTitle>{page.label}</CardTitle>
            <CardDescription>{moduleId}</CardDescription>
          </div>
          <Button variant="outline" size="sm" onClick={() => void load()} disabled={loading}>
            <RefreshCwIcon className={loading ? 'size-4 animate-spin' : 'size-4'} />
            <span>{t('Refresh')}</span>
          </Button>
        </CardHeader>
        <CardContent>
          {error && (
            <div className="mb-3 rounded-lg border border-red-500/30 bg-red-500/10 px-3 py-2 text-sm text-red-600 dark:text-red-400">
              {error}
            </div>
          )}
          <div className="overflow-x-auto">
            <Table>
              <TableHeader>
                <TableRow>
                  {columns.map((col) => (
                    <TableHead key={col}>{col}</TableHead>
                  ))}
                  {actions.length > 0 && <TableHead className="text-right">{t('Actions')}</TableHead>}
                </TableRow>
              </TableHeader>
              <TableBody>
                {rows.length === 0 ? (
                  <TableRow>
                    <TableCell
                      colSpan={Math.max(1, columns.length + (actions.length > 0 ? 1 : 0))}
                      className="text-center text-muted-foreground"
                    >
                      {loading ? t('Loading…') : t('No items yet.')}
                    </TableCell>
                  </TableRow>
                ) : (
                  rows.map((row, idx) => (
                    <TableRow
                      key={row.id !== undefined ? String(row.id) : String(idx)}
                      className="cursor-pointer"
                      onClick={() => setSelected(row)}
                    >
                      {columns.map((col) => (
                        <TableCell key={col}>
                          {col === 'status' || col === 'method' ? (
                            <Badge variant="outline">{formatCell(row[col])}</Badge>
                          ) : (
                            <span className={col === 'id' || col === 'path' ? 'font-mono text-xs' : undefined}>
                              {formatCell(row[col], col.endsWith('_at') ? 'timestamp' : undefined)}
                            </span>
                          )}
                        </TableCell>
                      ))}
                      {actions.length > 0 && (
                        <TableCell className="text-right" onClick={(e) => e.stopPropagation()}>
                          <div className="flex justify-end gap-1.5">
                            {actions.map((act) => (
                              <Button
                                key={`${act.method}:${act.endpoint}`}
                                variant="outline"
                                size="xs"
                                onClick={() => void runAction(act, row)}
                              >
                                {act.label}
                              </Button>
                            ))}
                          </div>
                        </TableCell>
                      )}
                    </TableRow>
                  ))
                )}
              </TableBody>
            </Table>
          </div>
        </CardContent>
      </Card>

      {selected && (
        <Card>
          <CardHeader className="flex flex-row items-center justify-between gap-2">
            <CardTitle className="text-sm">{t('Details')}</CardTitle>
            <Button variant="ghost" size="xs" onClick={() => setSelected(null)}>
              {t('Close')}
            </Button>
          </CardHeader>
          <CardContent>
            <pre className="max-h-96 overflow-auto rounded-lg bg-muted p-3 font-mono text-xs">
              {JSON.stringify(selected, null, 2)}
            </pre>
          </CardContent>
        </Card>
      )}
    </div>
  )
}

/**
 * Layer 2 (Official ESM): dynamically imports a module's embedded JS bundle
 * from `/aperio/api/modules/{id}/ui/{entry}` and invokes `mount(el, sdk)`.
 */
function EsmModuleView({
  moduleId,
  entry,
  context,
}: {
  moduleId: string
  entry: string
  context?: Record<string, unknown>
}) {
  const hostRef = useRef<HTMLDivElement | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    const el = hostRef.current
    if (!el) return
    let cleanup: (() => void) | undefined
    let cancelled = false

    const cleanEntry = entry.replace(/^\/+/, '')
    const url = `/aperio/api/modules/${encodeURIComponent(moduleId)}/ui/${cleanEntry}`

    import(/* @vite-ignore */ url)
      .then((mod: { mount?: (root: HTMLElement, sdk: unknown) => (() => void) | void; unmount?: () => void }) => {
        if (cancelled || !hostRef.current) return
        if (typeof mod.mount === 'function') {
          const sdk = {
            moduleId,
            context: context ?? {},
            request: (path: string, init?: RequestInit) => api.moduleRequest(moduleId, path, init),
          }
          const maybeDispose = mod.mount(hostRef.current, sdk)
          cleanup = typeof maybeDispose === 'function' ? maybeDispose : mod.unmount
        }
      })
      .catch((e) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e))
      })

    return () => {
      cancelled = true
      try {
        cleanup?.()
      } catch {
        // Ignore module unmount errors.
      }
      if (el) el.innerHTML = ''
    }
  }, [moduleId, entry, context])

  if (error) {
    return (
      <div className="rounded-lg border border-red-500/30 bg-red-500/10 px-3 py-2 text-sm text-red-600 dark:text-red-400">
        {error}
      </div>
    )
  }

  return <div ref={hostRef} className="w-full" />
}

/**
 * Layer 3 (Sandboxed 3rd-party iframe): isolates untrusted UI bundles inside
 * `<iframe sandbox="allow-scripts allow-forms">` with a `postMessage` bridge
 * strictly scoped to `/aperio/api/modules/{id}/...`.
 */
function IframeModuleView({
  moduleId,
  entry,
  title,
}: {
  moduleId: string
  entry: string
  title: string
}) {
  const iframeRef = useRef<HTMLIFrameElement | null>(null)
  const cleanEntry = entry.replace(/^\/+/, '')
  const src = `/aperio/api/modules/${encodeURIComponent(moduleId)}/ui/${cleanEntry}`

  useEffect(() => {
    const onMessage = async (event: MessageEvent) => {
      if (!iframeRef.current || event.source !== iframeRef.current.contentWindow) return
      const msg = event.data as {
        type?: string
        id?: string
        path?: string
        method?: string
        body?: unknown
      }
      if (!msg || msg.type !== 'aperio:api' || !msg.id || typeof msg.path !== 'string') return
      try {
        const init: RequestInit = { method: msg.method || 'GET' }
        if (msg.body !== undefined) {
          init.headers = { 'Content-Type': 'application/json' }
          init.body = JSON.stringify(msg.body)
        }
        const data = await api.moduleRequest(moduleId, msg.path, init)
        iframeRef.current?.contentWindow?.postMessage(
          { type: 'aperio:api:result', id: msg.id, ok: true, data },
          '*',
        )
      } catch (e) {
        iframeRef.current?.contentWindow?.postMessage(
          {
            type: 'aperio:api:result',
            id: msg.id,
            ok: false,
            error: e instanceof Error ? e.message : String(e),
          },
          '*',
        )
      }
    }
    window.addEventListener('message', onMessage)
    return () => window.removeEventListener('message', onMessage)
  }, [moduleId])

  return (
    <iframe
      ref={iframeRef}
      title={title}
      src={src}
      sandbox="allow-scripts allow-forms"
      className="min-h-[480px] w-full rounded-xl border bg-background"
    />
  )
}

export function DynamicModulePageView({
  moduleId,
  page,
}: {
  moduleId: string
  page: ModuleUiSpec
}) {
  if (page.kind === 'esm' && page.entry) {
    return <EsmModuleView moduleId={moduleId} entry={page.entry} />
  }
  if (page.kind === 'iframe' && page.entry) {
    return <IframeModuleView moduleId={moduleId} entry={page.entry} title={page.label} />
  }
  return <DeclarativeTableView moduleId={moduleId} page={page} />
}

function SlotCard({
  moduleId,
  slot,
  context,
}: {
  moduleId: string
  slot: ModuleUiSlotSpec
  context?: Record<string, unknown>
}) {
  const [data, setData] = useState<unknown>(null)
  useEffect(() => {
    if ((slot.kind && slot.kind !== 'declarative') || !slot.endpoint) return
    let live = true
    api
      .moduleRequest(moduleId, slot.endpoint)
      .then((res) => {
        if (live) setData(res)
      })
      .catch(() => {})
    return () => {
      live = false
    }
  }, [moduleId, slot.kind, slot.endpoint])

  if (slot.kind === 'esm' && slot.entry) {
    return <EsmModuleView moduleId={moduleId} entry={slot.entry} context={context} />
  }
  if (slot.kind === 'iframe' && slot.entry) {
    return <IframeModuleView moduleId={moduleId} entry={slot.entry} title={slot.title ?? moduleId} />
  }
  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-sm">{slot.title ?? moduleId}</CardTitle>
      </CardHeader>
      <CardContent>
        <pre className="overflow-auto rounded-md bg-muted p-2 font-mono text-xs">
          {JSON.stringify(data, null, 2)}
        </pre>
      </CardContent>
    </Card>
  )
}

/**
 * Renders every active module UI extension attached to a named dashboard slot
 * (such as `overview.widgets`, `token.form`, `client.detail`, or `settings.section`).
 */
export function ModuleSlotHost({
  slot,
  context,
}: {
  slot: string
  context?: Record<string, unknown>
}) {
  const { slotsFor } = useCapabilities()
  const entries = slotsFor(slot)
  if (entries.length === 0) return null
  return (
    <div className="flex flex-col gap-4">
      {entries.map((entry, idx) => (
        <SlotCard
          key={`${entry.moduleId}:${entry.slot.slot}:${idx}`}
          moduleId={entry.moduleId}
          slot={entry.slot}
          context={context}
        />
      ))}
    </div>
  )
}

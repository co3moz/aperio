import { RefreshCwIcon } from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useI18n, type Lang, type TFn } from '@/i18n'
import { api, type ModuleRowAction, type ModuleUiSlotSpec, type ModuleUiSpec } from '@/lib/api'
import { useCapabilities } from '@/lib/capabilities'
import {
  createModuleTranslator,
  localeMessagesFor,
  translateModuleText,
  type ModuleI18nMap,
} from '@/lib/moduleI18n'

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
  i18n,
}: {
  moduleId: string
  page: ModuleUiSpec
  i18n?: ModuleI18nMap
}) {
  const { lang, t } = useI18n()
  const mt = useCallback(
    (key: string, vars?: Record<string, string | number>) =>
      translateModuleText(key, lang, i18n, t, vars),
    [lang, i18n, t],
  )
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
      toast.success(mt(action.label))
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
            <CardTitle>{mt(page.label)}</CardTitle>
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
                    <TableHead key={col}>{mt(col)}</TableHead>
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
                                {mt(act.label)}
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

interface EsmModuleExports {
  mount?: (root: HTMLElement, sdk: EsmModuleSdk) => (() => void) | void
  unmount?: () => void
  onLocaleChange?: (lang: Lang, t: TFn, messages: Record<string, string>) => void
}

interface EsmModuleSdk {
  moduleId: string
  lang: Lang
  messages: Record<string, string>
  t: TFn
  context: Record<string, unknown>
  request: <T = unknown>(path: string, init?: RequestInit) => Promise<T>
}

/**
 * Layer 2 (Official ESM): dynamically imports a module's embedded JS bundle
 * from `/aperio/api/modules/{id}/ui/{entry}` and invokes `mount(el, sdk)`.
 */
function EsmModuleView({
  moduleId,
  entry,
  context,
  i18n,
}: {
  moduleId: string
  entry: string
  context?: Record<string, unknown>
  i18n?: ModuleI18nMap
}) {
  const { lang, t } = useI18n()
  const hostRef = useRef<HTMLDivElement | null>(null)
  const modRef = useRef<EsmModuleExports | null>(null)
  const [error, setError] = useState<string | null>(null)

  const messages = useMemo(() => localeMessagesFor(lang, i18n), [lang, i18n])
  const mt = useMemo(() => createModuleTranslator(lang, i18n, t), [lang, i18n, t])
  const latestLocaleRef = useRef({ lang, messages, mt })
  latestLocaleRef.current = { lang, messages, mt }

  useEffect(() => {
    const el = hostRef.current
    if (!el) return
    let cleanup: (() => void) | undefined
    let cancelled = false

    const cleanEntry = entry.replace(/^\/+/, '')
    const url = `/aperio/api/modules/${encodeURIComponent(moduleId)}/ui/${cleanEntry}`

    import(/* @vite-ignore */ url)
      .then((mod: EsmModuleExports) => {
        if (cancelled || !hostRef.current) return
        modRef.current = mod
        if (typeof mod.mount === 'function') {
          const cur = latestLocaleRef.current
          const sdk: EsmModuleSdk = {
            moduleId,
            lang: cur.lang,
            messages: cur.messages,
            t: cur.mt,
            context: context ?? {},
            request: (path, init) => api.moduleRequest(moduleId, path, init),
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
      modRef.current = null
      try {
        cleanup?.()
      } catch {
        // Ignore module unmount errors.
      }
      if (el) el.innerHTML = ''
    }
  }, [moduleId, entry, context])

  useEffect(() => {
    try {
      modRef.current?.onLocaleChange?.(lang, mt, messages)
    } catch {
      // Ignore locale callback errors in third-party modules.
    }
  }, [lang, mt, messages])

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
 * strictly scoped to `/aperio/api/modules/{id}/...` plus live locale updates.
 */
function IframeModuleView({
  moduleId,
  entry,
  title,
  i18n,
}: {
  moduleId: string
  entry: string
  title: string
  i18n?: ModuleI18nMap
}) {
  const { lang } = useI18n()
  const iframeRef = useRef<HTMLIFrameElement | null>(null)
  const messages = useMemo(() => localeMessagesFor(lang, i18n), [lang, i18n])
  const latestLocaleRef = useRef({ lang, messages })
  latestLocaleRef.current = { lang, messages }

  const cleanEntry = entry.replace(/^\/+/, '')
  const sep = cleanEntry.includes('?') ? '&' : '?'
  const src = `/aperio/api/modules/${encodeURIComponent(moduleId)}/ui/${cleanEntry}${sep}lang=${encodeURIComponent(lang)}`

  const sendLocale = useCallback(() => {
    const cur = latestLocaleRef.current
    iframeRef.current?.contentWindow?.postMessage(
      { type: 'aperio:locale', lang: cur.lang, messages: cur.messages },
      '*',
    )
  }, [])

  useEffect(() => {
    sendLocale()
  }, [lang, messages, sendLocale])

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
      if (!msg) return
      if (msg.type === 'aperio:locale:get') {
        sendLocale()
        return
      }
      if (msg.type !== 'aperio:api' || !msg.id || typeof msg.path !== 'string') return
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
  }, [moduleId, sendLocale])

  return (
    <iframe
      ref={iframeRef}
      title={title}
      src={src}
      onLoad={sendLocale}
      sandbox="allow-scripts allow-forms"
      className="min-h-[480px] w-full rounded-xl border bg-background"
    />
  )
}

export function DynamicModulePageView({
  moduleId,
  page,
  i18n,
}: {
  moduleId: string
  page: ModuleUiSpec
  i18n?: ModuleI18nMap
}) {
  const { lang, t } = useI18n()
  const title = translateModuleText(page.label, lang, i18n, t)
  if (page.kind === 'esm' && page.entry) {
    return <EsmModuleView moduleId={moduleId} entry={page.entry} i18n={i18n} />
  }
  if (page.kind === 'iframe' && page.entry) {
    return <IframeModuleView moduleId={moduleId} entry={page.entry} title={title} i18n={i18n} />
  }
  return <DeclarativeTableView moduleId={moduleId} page={page} i18n={i18n} />
}

/** How often a widget asks its module again. */
const SLOT_REFRESH_MS = 10_000

function SlotCard({
  moduleId,
  slot,
  context,
  i18n,
}: {
  moduleId: string
  slot: ModuleUiSlotSpec
  context?: Record<string, unknown>
  i18n?: ModuleI18nMap
}) {
  const { lang, t } = useI18n()
  const title = translateModuleText(slot.title ?? moduleId, lang, i18n, t)
  // `undefined` until the module has answered.
  const [data, setData] = useState<unknown>(undefined)
  useEffect(() => {
    const endpoint = slot.endpoint
    if ((slot.kind && slot.kind !== 'declarative') || !endpoint) return
    let live = true
    const load = () =>
      api
        .moduleRequest(moduleId, endpoint)
        .then((res) => {
          if (live) setData(res)
        })
        .catch(() => {
          if (live) setData(undefined)
        })
    void load()
    const timer = setInterval(() => void load(), SLOT_REFRESH_MS)
    return () => {
      live = false
      clearInterval(timer)
    }
  }, [moduleId, slot.kind, slot.endpoint])

  if (slot.kind === 'esm' && slot.entry) {
    return <EsmModuleView moduleId={moduleId} entry={slot.entry} context={context} i18n={i18n} />
  }
  if (slot.kind === 'iframe' && slot.entry) {
    return <IframeModuleView moduleId={moduleId} entry={slot.entry} title={title} i18n={i18n} />
  }
  // A widget with no answer takes no space: the module is still being asked, or
  // it refused this session (a server-wide view asked for by a tenant).
  if (data === undefined) return null
  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-sm">{title}</CardTitle>
      </CardHeader>
      <CardContent>
        <SlotData data={data} />
      </CardContent>
    </Card>
  )
}

/** A list reads as one line per item; anything else is shown as it came. */
function SlotData({ data }: { data: unknown }) {
  const { t } = useI18n()
  if (!Array.isArray(data)) {
    return (
      <pre className="overflow-auto rounded-md bg-muted p-2 font-mono text-xs">
        {JSON.stringify(data, null, 2)}
      </pre>
    )
  }
  if (data.length === 0) return <p className="text-sm text-muted-foreground">{t('No items yet.')}</p>
  return (
    <ul className="flex flex-col gap-1.5 text-sm">
      {data.map((item: unknown, idx) => {
        const [first, ...rest] =
          item && typeof item === 'object' ? Object.values(item).map((v) => formatCell(v)) : [formatCell(item)]
        return (
          <li key={idx} className="flex flex-wrap items-baseline gap-x-2">
            <span className="font-medium">{first}</span>
            <span className="text-muted-foreground">{rest.filter(Boolean).join(' · ')}</span>
          </li>
        )
      })}
    </ul>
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
          i18n={entry.i18n}
        />
      ))}
    </div>
  )
}

import type {
  CacheStats,
  ClientDetail,
  DeclaredTunnel,
  MaintenanceEntry,
  MetaPackView,
  ModuleMode,
  ModulesInventory,
  ModuleView,
  ScalingRecord,
  Subscriber,
  Webhook,
} from './api'

export interface ModuleChangePlan {
  willEnable: string[]
  willDisable: string[]
  /** Active modules that depend on a module being disabled or moved to on-demand. */
  affectedDependents: string[]
}

export interface AffectedTarget {
  /** Human-readable client or resource name. */
  target: string
  /** Module id whose deactivation impacts this target. */
  moduleId: string
  /** Short machine-friendly reason tag translated in the UI. */
  reasonKey:
    | 'allowed_ips'
    | 'bandwidth'
    | 'random_subdomain'
    | 'inspector_capture'
    | 'declared_tunnel'
    | 'pubsub_subscriber'
    | 'scaling_record'
    | 'maintenance_flag'
    | 'active_webhook'
    | 'inbox_entries'
    | 'cache_entries'
  /** Optional extra detail (such as hostname, topic count, or entry count). */
  detail?: string
}

export interface LiveImpactSnapshot {
  activeClients: ClientDetail[]
  declaredTunnels: DeclaredTunnel[]
  subscribers: Subscriber[]
  scaling: ScalingRecord[]
  maintenance: MaintenanceEntry[]
  webhooks: Webhook[]
  inboxCount: number
  cacheStats: CacheStats | null
}

function expandWithDependencies(ids: Iterable<string>, byId: Map<string, ModuleView>): Set<string> {
  const out = new Set<string>()
  const stack = [...ids]
  while (stack.length > 0) {
    const id = stack.pop()!
    if (out.has(id)) continue
    out.add(id)
    const mod = byId.get(id)
    if (mod) {
      for (const dep of mod.requires) {
        if (!out.has(dep)) stack.push(dep)
      }
    }
  }
  return out
}

function findActiveDependents(rootId: string, inventory: ModulesInventory): string[] {
  const active = new Set(inventory.modules.filter((m) => m.state === 'active').map((m) => m.id))
  const dependents = new Set<string>()
  const queue = [rootId]
  while (queue.length > 0) {
    const cur = queue.shift()!
    for (const mod of inventory.modules) {
      if (mod.id === rootId || !active.has(mod.id) || dependents.has(mod.id)) continue
      if (mod.requires.includes(cur)) {
        dependents.add(mod.id)
        queue.push(mod.id)
      }
    }
  }
  return [...dependents].sort()
}

/**
 * Predicts which modules will become active or inactive when applying a `@meta-pack`,
 * matching `ModuleHost::apply_settings` semantics on the server.
 */
export function computePackDiff(
  inventory: ModulesInventory,
  pack: MetaPackView,
): ModuleChangePlan {
  const byId = new Map(inventory.modules.map((m) => [m.id, m]))
  const defaults = inventory.modules
    .filter((m) => m.tier === 'default-enabled')
    .map((m) => m.id)

  const disabledSet = new Set<string>(
    pack.name === '@minimal-prod' ? defaults : [],
  )

  const requested = pack.name === '@full'
    ? inventory.modules.map((m) => m.id)
    : [...defaults, ...pack.modules]

  const nextActive = expandWithDependencies(requested, byId)
  for (const id of disabledSet) {
    nextActive.delete(id)
  }

  const willEnable: string[] = []
  const willDisable: string[] = []
  for (const mod of inventory.modules) {
    const isNowActive = mod.state === 'active'
    const willBeActive = nextActive.has(mod.id)
    if (!isNowActive && willBeActive) willEnable.push(mod.id)
    if (isNowActive && !willBeActive) willDisable.push(mod.id)
  }

  return {
    willEnable: willEnable.sort(),
    willDisable: willDisable.sort(),
    affectedDependents: [],
  }
}

/**
 * Predicts the impact of switching one module to `enabled`, `on-demand`, or `disabled`.
 */
export function computeSingleModuleDiff(
  inventory: ModulesInventory,
  mod: ModuleView,
  nextMode: ModuleMode,
): ModuleChangePlan {
  const byId = new Map(inventory.modules.map((m) => [m.id, m]))
  if (nextMode === 'enabled') {
    const needed = expandWithDependencies([mod.id], byId)
    const willEnable = [...needed]
      .filter((id) => byId.get(id)?.state !== 'active')
      .sort()
    return { willEnable, willDisable: [], affectedDependents: [] }
  }

  const willDisable = mod.state === 'active' ? [mod.id] : []
  const affectedDependents = mod.state === 'active' ? findActiveDependents(mod.id, inventory) : []
  return { willEnable: [], willDisable, affectedDependents }
}

function clientLabel(c: ClientDetail): string {
  const base = c.name || c.service_custom_name || c.service || c.id.slice(0, 8)
  const host = c.hostname_binds[0]
  return host ? `${base} (${host})` : base
}

/**
 * Maps modules being disabled to currently connected clients and active server resources
 * that rely on those modules.
 */
export function computeAffectedTargets(
  disablingIds: string[],
  live: LiveImpactSnapshot,
): AffectedTarget[] {
  const off = new Set(disablingIds)
  if (off.size === 0) return []
  const out: AffectedTarget[] = []
  const seen = new Set<string>()
  const push = (item: AffectedTarget) => {
    const key = `${item.moduleId}|${item.reasonKey}|${item.target}`
    if (seen.has(key)) return
    seen.add(key)
    out.push(item)
  }

  for (const c of live.activeClients) {
    const label = clientLabel(c)
    if (off.has('waf') && c.allowed_ips.length > 0) {
      push({
        target: label,
        moduleId: 'waf',
        reasonKey: 'allowed_ips',
        detail: `${c.allowed_ips.length} CIDR`,
      })
    }
    if (off.has('quotas') && c.bandwidth_bps != null && c.bandwidth_bps > 0) {
      push({
        target: label,
        moduleId: 'quotas',
        reasonKey: 'bandwidth',
      })
    }
    if (off.has('preview') && c.random_hostname) {
      push({
        target: label,
        moduleId: 'preview',
        reasonKey: 'random_subdomain',
        detail: c.random_hostname,
      })
    }
    if (off.has('inspector') && c.capture && !c.capture_disabled_by_server) {
      push({
        target: label,
        moduleId: 'inspector',
        reasonKey: 'inspector_capture',
      })
    }
  }

  if (off.has('tunnels') || off.has('exposes')) {
    const modId = off.has('tunnels') ? 'tunnels' : 'exposes'
    for (const tun of live.declaredTunnels) {
      push({
        target: tun.custom_name || tun.name,
        moduleId: modId,
        reasonKey: 'declared_tunnel',
        detail: `${tun.protocol} -> ${tun.target}`,
      })
    }
  }

  if (off.has('pubsub')) {
    for (const sub of live.subscribers) {
      push({
        target: sub.service || sub.token_name || sub.instance_group || 'client',
        moduleId: 'pubsub',
        reasonKey: 'pubsub_subscriber',
        detail: sub.topics.join(', '),
      })
    }
  }

  if (off.has('scaling')) {
    for (const rec of live.scaling) {
      push({
        target: rec.path ? `${rec.hostname}${rec.path}` : rec.hostname,
        moduleId: 'scaling',
        reasonKey: 'scaling_record',
      })
    }
  }

  if (off.has('maintenance')) {
    for (const m of live.maintenance) {
      push({
        target: m.hostname,
        moduleId: 'maintenance',
        reasonKey: 'maintenance_flag',
      })
    }
  }

  if (off.has('webhooks')) {
    for (const wh of live.webhooks) {
      if (wh.enabled) {
        push({
          target: wh.name,
          moduleId: 'webhooks',
          reasonKey: 'active_webhook',
        })
      }
    }
  }

  if (off.has('inbox') && live.inboxCount > 0) {
    push({
      target: 'Webhook Inbox',
      moduleId: 'inbox',
      reasonKey: 'inbox_entries',
      detail: String(live.inboxCount),
    })
  }

  if (off.has('cache') && live.cacheStats && live.cacheStats.entries > 0) {
    push({
      target: 'Response Cache',
      moduleId: 'cache',
      reasonKey: 'cache_entries',
      detail: String(live.cacheStats.entries),
    })
  }

  return out
}

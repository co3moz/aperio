import { describe, expect, it } from 'vitest'
import type { ClientDetail, MetaPackView, ModulesInventory, ModuleView } from './api'
import {
  computeAffectedTargets,
  computePackDiff,
  computeSingleModuleDiff,
  type LiveImpactSnapshot,
} from './moduleImpact'

function mod(
  id: string,
  state: ModuleView['state'],
  tier: 'default-enabled' | 'optional' = 'optional',
  requires: string[] = [],
): ModuleView {
  return {
    id,
    version: '0.14.0',
    category: 'test',
    description: id,
    tier,
    source: 'official',
    state,
    requires,
  }
}

function makeInventory(modules: ModuleView[]): ModulesInventory {
  return {
    abi_version: 1,
    modules_dir: './data/modules',
    allow_unsigned: false,
    modules,
    pending_requests: [],
    meta_packs: [],
  }
}

const emptyLive: LiveImpactSnapshot = {
  activeClients: [],
  declaredTunnels: [],
  subscribers: [],
  scaling: [],
  maintenance: [],
  webhooks: [],
  inboxCount: 0,
  cacheStats: null,
}

describe('moduleImpact', () => {
  it('lists currently active optional modules as willDisable when applying @starter', () => {
    const inv = makeInventory([
      mod('tunnels', 'active', 'default-enabled'),
      mod('inspector', 'active', 'default-enabled'),
      mod('stats', 'active', 'default-enabled'),
      mod('topology', 'active', 'default-enabled'),
      mod('waf', 'active', 'optional'),
      mod('cache', 'active', 'optional'),
      mod('inbox', 'disabled', 'optional'),
    ])
    const starter: MetaPackView = {
      name: '@starter',
      description: 'starter',
      modules: ['tunnels', 'inspector', 'stats', 'topology'],
    }
    const plan = computePackDiff(inv, starter)
    expect(plan.willEnable).toEqual([])
    expect(plan.willDisable).toEqual(['cache', 'waf'])
  })

  it('disables starter modules when applying @minimal-prod and enables tls/rate-limit/waf', () => {
    const inv = makeInventory([
      mod('tunnels', 'active', 'default-enabled'),
      mod('inspector', 'active', 'default-enabled'),
      mod('stats', 'active', 'default-enabled'),
      mod('topology', 'active', 'default-enabled'),
      mod('tls', 'disabled', 'optional'),
      mod('rate-limit', 'disabled', 'optional'),
      mod('waf', 'active', 'optional'),
    ])
    const minimal: MetaPackView = {
      name: '@minimal-prod',
      description: 'minimal',
      modules: ['tls', 'rate-limit', 'waf'],
    }
    const plan = computePackDiff(inv, minimal)
    expect(plan.willEnable).toEqual(['rate-limit', 'tls'])
    expect(plan.willDisable).toEqual(['inspector', 'stats', 'topology', 'tunnels'])
  })

  it('finds active dependents when disabling tunnels', () => {
    const inv = makeInventory([
      mod('tunnels', 'active', 'default-enabled'),
      mod('exposes', 'active', 'optional', ['tunnels']),
      mod('exposes-policy', 'active', 'optional', ['exposes']),
    ])
    const plan = computeSingleModuleDiff(inv, inv.modules[0], 'disabled')
    expect(plan.willDisable).toEqual(['tunnels'])
    expect(plan.affectedDependents).toEqual(['exposes', 'exposes-policy'])
  })

  it('detects live clients and resources impacted by disabling modules', () => {
    const client: Partial<ClientDetail> = {
      id: 'c1',
      name: 'prod_eu',
      service: 'api',
      hostname_binds: ['api.example.com'],
      allowed_ips: ['10.0.0.0/8'],
      bandwidth_bps: 1000000,
      random_hostname: 'abc.preview.example.com',
      capture: true,
      capture_disabled_by_server: false,
    }
    const live: LiveImpactSnapshot = {
      ...emptyLive,
      activeClients: [client as ClientDetail],
      declaredTunnels: [
        { name: 'postgres', protocol: 'tcp', target: '127.0.0.1:5432' } as LiveImpactSnapshot['declaredTunnels'][number],
      ],
      subscribers: [
        { instance_group: 'g1', service: 'deployer', token_name: 'tok', connections: 1, topics: ['deploy/#'] },
      ],
      scaling: [
        { id: '1', hostname: 'app.example.com', path: null, url: 'https://x', authenticated: true, min: 0 } as LiveImpactSnapshot['scaling'][number],
      ],
    }

    const targets = computeAffectedTargets(
      ['waf', 'quotas', 'preview', 'tunnels', 'pubsub', 'scaling'],
      live,
    )
    expect(targets.map((t) => t.reasonKey)).toEqual([
      'allowed_ips',
      'bandwidth',
      'random_subdomain',
      'declared_tunnel',
      'pubsub_subscriber',
      'scaling_record',
    ])
    expect(targets[0].target).toBe('prod_eu (api.example.com)')
  })

  it('returns empty list when no clients are affected', () => {
    expect(computeAffectedTargets(['waf', 'cache'], emptyLive)).toEqual([])
  })
})

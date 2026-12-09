import { describe, expect, it } from 'vitest'
import type { ClientDetail, ModulesInventory, ModuleView } from './api'
import {
  computeAffectedTargets,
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
  it('enables required dependencies when enabling a dependent module', () => {
    const inv = makeInventory([
      mod('tunnels', 'disabled', 'default-enabled'),
      mod('exposes', 'disabled', 'optional', ['tunnels']),
      mod('exposes-policy', 'disabled', 'optional', ['exposes']),
    ])
    const plan = computeSingleModuleDiff(inv, inv.modules[2], 'enabled')
    expect(plan.willEnable).toEqual(['exposes', 'exposes-policy', 'tunnels'])
    expect(plan.willDisable).toEqual([])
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

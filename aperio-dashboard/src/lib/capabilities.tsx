import { createContext, useContext, useMemo, type ReactNode } from 'react'
import { useStream } from '@/hooks/useStream'
import { api, type CapabilitiesPayload, type ModuleUiSlotSpec, type ModuleUiSpec, type Role } from './api'
import type { ModuleI18nMap } from './moduleI18n'

export interface DynamicPageEntry {
  key: string
  moduleId: string
  moduleName: string
  description?: string
  minRole: Role
  page: ModuleUiSpec
  i18n?: ModuleI18nMap
}

export interface DynamicSlotEntry {
  moduleId: string
  slot: ModuleUiSlotSpec
  i18n?: ModuleI18nMap
}

function parseRole(raw?: string): Role {
  if (raw === 'admin' || raw === 'operator' || raw === 'viewer') return raw
  return 'viewer'
}

interface CapabilitiesContextValue {
  capabilities: CapabilitiesPayload | null
  /** True only once the server reports `id` as currently active. */
  isActive: (moduleId: string) => boolean
  /** True when `moduleId` is active and supplies its own dynamic `Manifest.ui`. */
  hasDynamicUi: (moduleId: string) => boolean
  /** Stable fingerprint of active modules for re-fetching dependent schemas. */
  activeModulesKey: string
  /** Every active dynamic UI page regardless of placement. */
  dynamicPages: DynamicPageEntry[]
  /** Active dynamic pages placed directly in the sidebar (`nav-page`). */
  dynamicNavPages: DynamicPageEntry[]
  /** Active dynamic pages placed inside Settings (`settings-pane`). */
  dynamicSettingsPanes: DynamicPageEntry[]
  /** Active dynamic pages placed inside Tools (`tools-pane`). */
  dynamicToolsPanes: DynamicPageEntry[]
  /** Dynamic slots registered by active modules for a named host slot. */
  slotsFor: (slotName: string) => DynamicSlotEntry[]
  /** Re-fetches `/aperio/api/capabilities` from the server. */
  refresh: () => void
}

const DEFAULT_CTX: CapabilitiesContextValue = {
  capabilities: null,
  isActive: () => false,
  hasDynamicUi: () => false,
  activeModulesKey: '',
  dynamicPages: [],
  dynamicNavPages: [],
  dynamicSettingsPanes: [],
  dynamicToolsPanes: [],
  slotsFor: () => [],
  refresh: () => {},
}

const CapabilitiesContext = createContext<CapabilitiesContextValue>(DEFAULT_CTX)

export function CapabilitiesProvider({ children }: { children: ReactNode }) {
  // Subscribes to the live `capabilities` SSE topic (with a 30s polling
  // fallback) so enabling, disabling, or on-demand waking any module updates
  // every open dashboard tab immediately.
  const { data: capabilities, refresh } = useStream('capabilities', api.capabilities, 30_000)

  const value = useMemo<CapabilitiesContextValue>(() => {
    const activeSet = capabilities ? new Set(capabilities.active) : null
    // A feature the server has built in (`tunnels`, `cache`, ...) is always
    // there; it is gated by its own settings, not by a module.
    const builtIn = new Set(capabilities?.built_in ?? [])
    const isActive = (id: string) => builtIn.has(id) || (activeSet ? activeSet.has(id) : false)

    const dynamicPages: DynamicPageEntry[] = []
    const dynamicNavPages: DynamicPageEntry[] = []
    const dynamicSettingsPanes: DynamicPageEntry[] = []
    const dynamicToolsPanes: DynamicPageEntry[] = []
    const dynamicUiIds = new Set<string>()
    const slotsByName = new Map<string, DynamicSlotEntry[]>()

    for (const mod of capabilities?.modules ?? []) {
      if (mod.state !== 'active') continue
      if (mod.ui) {
        dynamicUiIds.add(mod.id)
        const entry: DynamicPageEntry = {
          key: `mod:${mod.id}`,
          moduleId: mod.id,
          moduleName: mod.id,
          description: mod.description,
          minRole: parseRole(mod.ui.min_role),
          page: mod.ui,
          i18n: mod.i18n,
        }
        dynamicPages.push(entry)
        if (mod.ui.placement === 'settings-pane') dynamicSettingsPanes.push(entry)
        else if (mod.ui.placement === 'tools-pane') dynamicToolsPanes.push(entry)
        else dynamicNavPages.push(entry)
      }
      for (const slot of mod.ui_slots ?? []) {
        const list = slotsByName.get(slot.slot) ?? []
        list.push({ moduleId: mod.id, slot, i18n: mod.i18n })
        slotsByName.set(slot.slot, list)
      }
    }

    const activeModulesKey = capabilities
      ? `${[...capabilities.active].sort().join(',')}|${[...dynamicUiIds].sort().join(',')}`
      : ''

    return {
      capabilities,
      isActive,
      hasDynamicUi: (id: string) => dynamicUiIds.has(id),
      activeModulesKey,
      dynamicPages,
      dynamicNavPages,
      dynamicSettingsPanes,
      dynamicToolsPanes,
      slotsFor: (slotName: string) => slotsByName.get(slotName) ?? [],
      refresh,
    }
  }, [capabilities, refresh])

  return <CapabilitiesContext.Provider value={value}>{children}</CapabilitiesContext.Provider>
}

export function useCapabilities(): CapabilitiesContextValue {
  return useContext(CapabilitiesContext)
}

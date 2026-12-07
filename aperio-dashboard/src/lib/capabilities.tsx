import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'
import { api, type CapabilitiesPayload, type ModuleUiSlotSpec, type ModuleUiSpec } from './api'

export interface DynamicPageEntry {
  key: string
  moduleId: string
  moduleName: string
  page: ModuleUiSpec
}

export interface DynamicSlotEntry {
  moduleId: string
  slot: ModuleUiSlotSpec
}

interface CapabilitiesContextValue {
  capabilities: CapabilitiesPayload | null
  /** True while loading or when `id` is currently active on the server. */
  isActive: (moduleId: string) => boolean
  /** Dynamic pages contributed by active modules. */
  dynamicPages: DynamicPageEntry[]
  /** Dynamic slots registered by active modules for a named host slot. */
  slotsFor: (slotName: string) => DynamicSlotEntry[]
  /** Re-fetches `/aperio/api/capabilities` from the server. */
  refresh: () => void
}

const DEFAULT_CTX: CapabilitiesContextValue = {
  capabilities: null,
  isActive: () => true,
  dynamicPages: [],
  slotsFor: () => [],
  refresh: () => {},
}

const CapabilitiesContext = createContext<CapabilitiesContextValue>(DEFAULT_CTX)

export function CapabilitiesProvider({ children }: { children: ReactNode }) {
  const [capabilities, setCapabilities] = useState<CapabilitiesPayload | null>(null)
  const [seq, setSeq] = useState(0)

  const refresh = useCallback(() => {
    setSeq((n) => n + 1)
  }, [])

  useEffect(() => {
    let live = true
    api
      .capabilities()
      .then((data) => {
        if (live) setCapabilities(data)
      })
      .catch(() => {
        // Keep previous capabilities snapshot if transient fetch fails.
      })
    return () => {
      live = false
    }
  }, [seq])

  const value = useMemo<CapabilitiesContextValue>(() => {
    const activeSet = capabilities ? new Set(capabilities.active) : null
    const isActive = (id: string) => (activeSet ? activeSet.has(id) : true)

    const dynamicPages: DynamicPageEntry[] = []
    const slotsByName = new Map<string, DynamicSlotEntry[]>()

    for (const mod of capabilities?.modules ?? []) {
      if (mod.state !== 'active') continue
      if (mod.ui) {
        dynamicPages.push({
          key: `mod:${mod.id}`,
          moduleId: mod.id,
          moduleName: mod.id,
          page: mod.ui,
        })
      }
      for (const slot of mod.ui_slots ?? []) {
        const list = slotsByName.get(slot.slot) ?? []
        list.push({ moduleId: mod.id, slot })
        slotsByName.set(slot.slot, list)
      }
    }

    return {
      capabilities,
      isActive,
      dynamicPages,
      slotsFor: (slotName: string) => slotsByName.get(slotName) ?? [],
      refresh,
    }
  }, [capabilities, refresh])

  return <CapabilitiesContext.Provider value={value}>{children}</CapabilitiesContext.Provider>
}

export function useCapabilities(): CapabilitiesContextValue {
  return useContext(CapabilitiesContext)
}

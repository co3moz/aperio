import {
  ActivityIcon,
  BellIcon,
  BlocksIcon,
  CableIcon,
  DatabaseIcon,
  GaugeIcon,
  GlobeIcon,
  InboxIcon,
  LayersIcon,
  LockIcon,
  RadioTowerIcon,
  ServerIcon,
  ShieldAlertIcon,
  ShieldCheckIcon,
  TerminalIcon,
  WaypointsIcon,
  WebhookIcon,
  WrenchIcon,
  type LucideIcon,
} from 'lucide-react'

const MODULE_ICONS: Record<string, LucideIcon> = {
  activity: ActivityIcon,
  alert: BellIcon,
  alerts: BellIcon,
  bell: BellIcon,
  blocks: BlocksIcon,
  cable: CableIcon,
  database: DatabaseIcon,
  gauge: GaugeIcon,
  globe: GlobeIcon,
  inbox: InboxIcon,
  layers: LayersIcon,
  lock: LockIcon,
  radio: RadioTowerIcon,
  server: ServerIcon,
  shield: ShieldCheckIcon,
  'shield-alert': ShieldAlertIcon,
  terminal: TerminalIcon,
  waypoints: WaypointsIcon,
  webhook: WebhookIcon,
  wrench: WrenchIcon,
}

/** Resolves a module manifest icon identifier to a Lucide icon component. */
export function moduleIcon(name?: string): LucideIcon {
  if (!name) return BlocksIcon
  return MODULE_ICONS[name.trim().toLowerCase()] ?? BlocksIcon
}

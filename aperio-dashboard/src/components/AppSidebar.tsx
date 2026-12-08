import {
  ActivityIcon,
  CableIcon,
  ChartPieIcon,
  ConstructionIcon,
  GaugeIcon,
  HeartPulseIcon,
  GlobeIcon,
  KeyRoundIcon,
  LayoutDashboardIcon,
  Link2Icon,
  LogOutIcon,
  ChevronsUpDownIcon,
  ServerIcon,
  UserRoundIcon,
  Settings2Icon,
  FingerprintIcon,
  ShieldCheckIcon,
  WaypointsIcon,
  WrenchIcon,
} from 'lucide-react'
import { AperioMark } from './AperioMark'
import { AperioWordmark } from './AperioWordmark'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { OrgSwitcher } from './OrgSwitcher'
import type { PaneSpec } from './PaneDialog'
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarMenuSub,
  SidebarMenuSubButton,
  SidebarMenuSubItem,
  SidebarRail,
} from '@/components/ui/sidebar'
import { useI18n } from '@/i18n'
import type { Role } from '@/lib/api'
import { useCapabilities } from '@/lib/capabilities'
import { formatUptime } from '@/lib/format'
import { translateModuleText } from '@/lib/moduleI18n'
import { moduleIcon } from '@/lib/moduleIcons'

export type Page =
  | 'overview'
  | 'clients'
  | 'tunnels'
  | 'traffic'
  | 'inbox'
  | 'breakdown'
  | 'topology'
  | 'tokens'
  | 'share'
  | 'maintenance'
  | 'scaling'
  | 'settings'
  | 'modules'
  | 'server'
  | 'export'
  | 'webhooks'
  | 'messages'
  | 'audit'
  | 'users'
  | 'organizations'
  | 'api'
  | 'config-builder'

export interface PageSpec {
  id: Page
  label: string
  icon: typeof GlobeIcon
  hint: string
  /** The article under docs/ for this page, linked from the page header. */
  docs?: string
  /** Minimum role that may see/open this page (default: viewer). */
  minRole?: Role
  /** Only visible to the built-in `aperio` super-admin (organization mgmt). */
  masterOnly?: boolean
  /** Optional server module ID that must be active for this page to appear. */
  module?: string
}

export const PAGE_GROUPS: { label: string; pages: PageSpec[] }[] = [
  {
    label: 'Overview',
    pages: [
      { id: 'overview', label: 'Overview', icon: LayoutDashboardIcon, hint: 'Stats & live activity', docs: '06-operations-and-observability.md#live-overview' },
      { id: 'clients', label: 'Clients', icon: ServerIcon, hint: 'Active tunnel connections', docs: '06-operations-and-observability.md#clients' },
      { id: 'tunnels', label: 'Tunnels', icon: CableIcon, hint: 'Private services reachable with aperio-client bind', docs: '05-traffic-and-tunnels.md#part-2-private-tcpudp-tunnels', module: 'tunnels' },
    ],
  },
  {
    label: 'Traffic',
    pages: [
      { id: 'traffic', label: 'Live Traffic', icon: ActivityIcon, hint: 'Requests in real time, table or console', docs: '06-operations-and-observability.md#live-traffic' },
      { id: 'breakdown', label: 'Breakdown', icon: ChartPieIcon, hint: 'Traffic by token & hostname', docs: '06-operations-and-observability.md#breakdown', module: 'stats' },
      { id: 'topology', label: 'Topology', icon: WaypointsIcon, hint: 'Routes, clients & backends as a live map', docs: '06-operations-and-observability.md#topology', module: 'topology' },
    ],
  },
  {
    label: 'Access',
    pages: [
      { id: 'tokens', label: 'API Tokens', icon: KeyRoundIcon, hint: 'Scoped tunnel credentials', docs: '04-access-and-tenants.md#part-2-tunnel-tokens' },
      { id: 'share', label: 'Share Links', icon: Link2Icon, hint: 'Temporary visitor access', docs: '04-access-and-tenants.md#share-links', module: 'share-links' },
      { id: 'maintenance', label: 'Maintenance', icon: ConstructionIcon, hint: 'Per-hostname 503 switch', docs: '06-operations-and-observability.md#maintenance', module: 'maintenance' },
      { id: 'scaling', label: 'Autoscaling', icon: GaugeIcon, hint: 'Cold start & scale-out records', docs: 'modules/observability-and-automation.md#scaling', module: 'scaling' },
    ],
  },
  {
    label: 'System',
    pages: [
      // Two entries for eight pages: each opens as a pane of a dialog rather
      // than as a full-screen page, so the sidebar should not read as if they
      // were eight destinations. The pages themselves still exist, which is
      // what keeps their links working.
      { id: 'settings', label: 'Settings', icon: Settings2Icon, hint: 'Server, organizations and users', docs: '06-operations-and-observability.md#settings', minRole: 'admin' },
      { id: 'audit', label: 'Tools', icon: WrenchIcon, hint: 'Audit log, API explorer and config builder', docs: '06-operations-and-observability.md#tools' },
      // The server itself, as distinct from the traffic through it: the
      // process, its store and its cache, which used to sit at the bottom
      // of the Breakdown page where nobody looking for the server looked.
      { id: 'server', label: 'Server Health', icon: HeartPulseIcon, hint: 'Process, store and cache health', docs: '06-operations-and-observability.md#breakdown', minRole: 'admin', masterOnly: true },
    ],
  },
]

export const PAGES: PageSpec[] = PAGE_GROUPS.flatMap((g) => g.pages)

export const ROLE_ORDER: Record<Role, number> = { viewer: 0, operator: 1, admin: 2 }

/** Pages the given role may access. Master-only pages (organization
 *  management) are visible solely to the built-in `aperio` super-admin. */
export function pagesForRole(role: Role, serverAdmin = false): PageSpec[] {
  return PAGES.filter(
    (p) => ROLE_ORDER[role] >= ROLE_ORDER[p.minRole ?? 'viewer'] && (!p.masterOnly || serverAdmin),
  )
}

export function AppSidebar({
  page,
  activeDynamicPage,
  overlay,
  settingsPanes,
  toolsPanes,
  onNavigate,
  onOpenPane,
  onSelectDynamicPage,
  username,
  sessionSeconds,
  version,
  role,
  serverAdmin,
  selectedOrg,
  reachableOrgs,
  onSignOut,
  onOpenTotp,
  onOpenPasskeys,
}: {
  page: Page
  activeDynamicPage?: string | null
  /** The dialog pane open over the page, if one is. */
  overlay: string | null
  /** The panes this session may open, listed under Settings and Tools so
   *  every one has a door of its own (planned_features #162). */
  settingsPanes: PaneSpec<string>[]
  toolsPanes: PaneSpec<string>[]
  onNavigate: (page: Page) => void
  onOpenPane: (pane: string) => void
  onSelectDynamicPage?: (key: string) => void
  /** Signed-in identity, shown in the footer entry. */
  username: string
  sessionSeconds: number | null
  version: string | null
  role: Role
  serverAdmin: boolean
  selectedOrg: string
  /** How many organizations a grant reaches; the picker appears past one. */
  reachableOrgs: number
  onSignOut: () => void
  onOpenTotp: () => void
  onOpenPasskeys: () => void
}) {
  const { lang, t } = useI18n()
  const { isActive, dynamicNavPages } = useCapabilities()
  const order = ROLE_ORDER[role]
  const visibleDynamicNav = dynamicNavPages.filter((dp) => order >= ROLE_ORDER[dp.minRole])
  return (
    <Sidebar collapsible="icon">
      <SidebarHeader>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton size="lg" className="pointer-events-none">
              {/* No tile behind the mark: it stands on the sidebar itself and
                  takes `--sidebar-foreground`, which is near-black in the light
                  theme and near-white in the dark one. Inherited rather than
                  named, so it stays right if the palette moves. */}
              <div className="flex size-8 shrink-0 items-center justify-center">
                {/* `!` because SidebarMenuButton's base carries `[&_svg]:size-4`,
                    a descendant selector that outranks a plain size utility on
                    specificity and pins every nested icon to 16px. */}
                <AperioMark className="size-[30px]!" />
              </div>
              <div className="grid flex-1 text-left leading-tight">
                <AperioWordmark className="truncate text-[15px] font-normal" />
                <span className="truncate text-xs text-muted-foreground">
                  {version ? `v${version}` : '…'}
                </span>
              </div>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
        {(serverAdmin || reachableOrgs > 1) && <OrgSwitcher selectedOrg={selectedOrg} />}
      </SidebarHeader>
      <SidebarContent>
        {PAGE_GROUPS.map((group) => {
          const pages = group.pages.filter(
            (p) =>
              order >= ROLE_ORDER[p.minRole ?? 'viewer'] &&
              (!p.masterOnly || serverAdmin) &&
              (!p.module || isActive(p.module)),
          )
          if (pages.length === 0) return null
          return (
            <SidebarGroup key={group.label}>
              <SidebarGroupLabel>{t(group.label)}</SidebarGroupLabel>
              <SidebarGroupContent>
                <SidebarMenu>
                  {pages.map((p) => {
                    const children = p.id === 'settings' ? settingsPanes : p.id === 'audit' ? toolsPanes : []
                    const childOpen = children.some((c) => c.id === overlay)
                    return (
                      <SidebarMenuItem key={p.id}>
                        <SidebarMenuButton
                          tooltip={t(p.label)}
                          isActive={overlay ? childOpen : !activeDynamicPage && page === p.id}
                          onClick={() => onNavigate(p.id)}
                        >
                          <p.icon />
                          <span>{t(p.label)}</span>
                        </SidebarMenuButton>
                        {children.length > 0 && (
                          <SidebarMenuSub>
                            {children.map((c) => {
                              const childLabel = translateModuleText(c.label, lang, c.i18n, t)
                              return (
                                <SidebarMenuSubItem key={c.id}>
                                  <SidebarMenuSubButton
                                    render={<button type="button" className="w-full" />}
                                    isActive={overlay === c.id}
                                    onClick={() => onOpenPane(c.id)}
                                  >
                                    <c.icon />
                                    <span>{childLabel}</span>
                                  </SidebarMenuSubButton>
                                </SidebarMenuSubItem>
                              )
                            })}
                          </SidebarMenuSub>
                        )}
                      </SidebarMenuItem>
                    )
                  })}
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
          )
        })}
        {visibleDynamicNav.length > 0 && onSelectDynamicPage && (
          <SidebarGroup>
            <SidebarGroupLabel>{t('Modules')}</SidebarGroupLabel>
            <SidebarGroupContent>
              <SidebarMenu>
                {visibleDynamicNav.map((dp) => {
                  const label = translateModuleText(dp.page.label, lang, dp.i18n, t)
                  const Icon = moduleIcon(dp.page.icon)
                  return (
                    <SidebarMenuItem key={dp.key}>
                      <SidebarMenuButton
                        tooltip={label}
                        isActive={!overlay && activeDynamicPage === dp.key}
                        onClick={() => onSelectDynamicPage(dp.key)}
                      >
                        <Icon />
                        <span>{label}</span>
                      </SidebarMenuButton>
                    </SidebarMenuItem>
                  )
                })}
              </SidebarMenu>
            </SidebarGroupContent>
          </SidebarGroup>
        )}
      </SidebarContent>
      <SidebarFooter>
        <SidebarMenu>
          <SidebarMenuItem>
            {/* The footer is where the signed-in identity lives, with its
                actions behind it: three flat buttons competed with the
                navigation above them for the same visual weight, when none of
                them is a place you go. */}
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <SidebarMenuButton
                    size="lg"
                    tooltip={username}
                    className="data-[state=open]:bg-sidebar-accent"
                  />
                }
              >
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-sidebar-accent text-sidebar-accent-foreground">
                  <UserRoundIcon className="size-4" />
                </div>
                <div className="grid flex-1 text-left leading-tight">
                  <span className="truncate text-sm font-medium">{username}</span>
                  <span className="truncate text-xs text-muted-foreground">
                    {role === 'admin'
                      ? t('Admin')
                      : role === 'operator'
                        ? t('Operator')
                        : t('Viewer')}
                  </span>
                </div>
                <ChevronsUpDownIcon className="ml-auto size-4 opacity-60" />
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end" side="top" className="min-w-56">
                <div className="px-3 py-2 text-xs text-muted-foreground">
                  {sessionSeconds != null
                    ? t('Session expires in {duration}', {
                        duration: formatUptime(sessionSeconds),
                      })
                    : username}
                </div>
                <DropdownMenuSeparator />
                {isActive('auth-totp') && (
                  <DropdownMenuItem onClick={onOpenTotp}>
                    <ShieldCheckIcon className="size-4 opacity-70" />
                    <span className="flex-1">{t('Two-factor auth')}</span>
                  </DropdownMenuItem>
                )}
                {isActive('auth-passkeys') && (
                  <DropdownMenuItem onClick={onOpenPasskeys}>
                    <FingerprintIcon className="size-4 opacity-70" />
                    <span className="flex-1">{t('Passkeys')}</span>
                  </DropdownMenuItem>
                )}
                <DropdownMenuSeparator />
                <DropdownMenuItem onClick={onSignOut}>
                  <LogOutIcon className="size-4 opacity-70" />
                  <span className="flex-1">{t('Sign out')}</span>
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarFooter>
      {/* The edge rail: a click target along the whole border for collapsing
          the sidebar, so the toggle is not only the one button in the page
          header. */}
      <SidebarRail />
    </Sidebar>
  )
}

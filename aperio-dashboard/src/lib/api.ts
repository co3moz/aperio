import type { JsonSchema } from './configSchema'
// Typed client for the aperio-server dashboard API. Shapes mirror the
// Serialize structs in aperio-server (main.rs, stats.rs, tokens.rs, ...).

export interface PeriodStats {
  requests: number
  success: number
  failed: number
  bytes_sent: number
  bytes_received: number
  duration_ms: number
}

export interface PersistentStats {
  total_requests: number
  total_success: number
  total_failed: number
  total_bytes_sent: number
  total_bytes_received: number
  total_request_duration_ms: number
  periods: Record<string, PeriodStats>
  by_token: Record<string, PeriodStats>
  by_hostname: Record<string, PeriodStats>
}

export interface ClientDetail {
  id: string
  /**
   * Which of the connection's services this row is. A connection can carry
   * several, so `id` alone does not identify a row: the pair does, and it is
   * what the config, override and enabled endpoints take.
   */
  service_index: number
  ip: string
  connected_for_seconds: number
  request_count: number
  path_bind: string | null
  /** Every hostname routed to this connection, the client's own declared ones
   *  first, then the token-granted and random-subdomain ones. */
  hostname_binds: string[]
  /** The subset of `hostname_binds` the client asked for itself. */
  declared_hostnames: string[]
  /** The random subdomain the server assigned, if any. */
  random_hostname: string | null
  token_name: string | null
  last_ping_seconds_ago: number | null
  max_concurrent: number | null
  version: string | null
  /** What the operator calls this client (`name:` in its file), shown instead
   *  of its id. Absent from a client that sends none. */
  name?: string | null
  /** Handle of the service this connection exposes. */
  service: string | null
  /** What that service is called on screen, when its file said so. */
  service_custom_name?: string | null
  public: boolean
  visitor_auth: boolean
  allowed_ips: string[]
  protocol: number | null
  protocol_mismatch: boolean
  backend_healthy: boolean
  /** False only while a configured health check hasn't completed its first probe. */
  backend_probed: boolean
  /** What the client reports about itself (null when it does not, and the
   *  process figures are null where they cannot be read without guessing). */
  cpu_percent: number | null
  rss_bytes: number | null
  rtt_ms: number | null
  jitter_ms: number | null
  reconnects: number | null
  priority: number
  bandwidth_bps: number | null
  healthy: boolean
  draining: boolean
  /** Passively ejected from routing right now after crossing the outlier
   * failure threshold (re-admitted automatically). The connection stays up. */
  ejected: boolean
  enabled: boolean
  /** The service opted into caching (`cache: true`) but the server's response
   * cache is disabled (APERIO_CACHE off), so the opt-in has no effect. */
  cache_ignored: boolean
  /** False when this service asked not to be recorded (`capture: false`). */
  capture: boolean
  /** True when the service allows capture but the server has the inspector off. */
  capture_disabled_by_server: boolean
  instance_id: string | null
  instance_id_shared: boolean
  /** Process-wide instance group (the client's raw client_id base), shared by
   * every service and parallel connection of one client process. Used to group
   * connections in the UI so a multi-connection client shows as one entity.
   * null for clients that predate the x-aperio-instance header. */
  instance_group: string | null
}

/** One setting whose effective value differs from what was configured. */
export interface ConfigNoteView {
  field: string
  /** What was configured, as written (empty = nothing was configured). */
  declared: string
  effective: string
  reason: string
  /** `client` = the client resolved it before announcing it; `server` = it was
   *  announced as configured but the server is not honoring it. */
  source: 'client' | 'server'
}

/** A connection's effective configuration, for the config dialog. */
export interface ClientConfigView {
  yaml: string
  notes: ConfigNoteView[]
}

export interface ServerStats {
  total_requests: number
  successful_requests: number
  failed_requests: number
  total_bytes_transferred: number
  connected_clients_count: number
  uptime_seconds: number
  pending_requests_count: number
  active_clients: ClientDetail[]
  persistent: PersistentStats
  avg_response_ms: number
  today: PeriodStats
}

export interface RequestLog {
  id: string
  timestamp: string
  method: string
  uri: string
  status: number | null
  duration_ms: number
  error: string | null
  /** Request hostname (absent for failures resolved before routing). */
  host?: string | null
}

export interface CapturedRequest {
  id: string
  timestamp: string
  method: string
  uri: string
  req_headers: [string, string][]
  req_body: string | null
  req_body_truncated: boolean
  status: number
  resp_headers: [string, string][]
  resp_body: string | null
  resp_body_truncated: boolean
  resp_streamed: boolean
  duration_ms: number
  timeline?: RequestTimeline
  /** Connection id of the client that served it: what an action addresses. */
  client_id: string
  /** What that client calls itself, if anything: what a person reads. */
  client_name: string | null
}

/** Microsecond offsets from the server first receiving the request; client
 *  stages are estimated anchors (transit split evenly) when present. */
/** The per-stage offsets of one captured request, in microseconds.
 *
 * The optional stages are `number | null`, not `number | undefined`, because
 * that is what arrives: the server serializes `Option<u64>` without
 * `skip_serializing_if`, so an absent stage is the JSON value `null` and the
 * key is present. Declaring them optional was a lie the compiler then helped
 * enforce, and a guard written as `!== undefined` passed for every `null`,
 * which is how a streamed response drew six rows reading `+null µs`.
 */
export interface RequestTimeline {
  /** A connected client was available: the end of any wait for one. */
  client_ready_us: number | null
  /** Admitted past the server-wide concurrency limit. */
  admitted_us: number | null
  /** A serving client was chosen: routing done. */
  selected_us: number | null
  dispatched_us: number
  client_received_us: number | null
  backend_sent_us: number | null
  backend_first_byte_us: number | null
  backend_done_us: number | null
  client_responded_us: number | null
  response_received_us: number
  finished_us: number
  estimated_anchor: boolean
}

export interface StageStat {
  stage: string
  count: number
  mean_us: number
  stddev_us: number
  last_us?: number | null
  anomalous: boolean
}

export interface RouteStageStats {
  host: string
  stages: StageStat[]
}

export interface ReplayResult {
  status: number
  duration_ms: number
}

export interface TokenView {
  id: string
  name: string
  token_prefix: string
  hostnames: string[]
  paths: string[]
  allowed_ips: string[]
  created_at: number
  expires_at: number | null
  expired: boolean
  max_rps: number | null
  daily_max_bytes: number | null
  /** Parallel connections per service; null = the server's own ceiling. */
  max_connections: number | null
  allow_public: boolean
  allow_server_side: boolean
  allow_bind: boolean
  /** May open public ports for the tunnels its clients declare. */
  allow_expose: boolean
  allow_otel: boolean
  /** Topic filters this token may publish to and subscribe to. */
  topics: string[]
  canary: boolean
}

export interface AdminKeyView {
  id: string
  name: string
  key_prefix: string
  role: 'viewer' | 'operator' | 'admin'
  org_id: string | null
  created_at: number
  expires_at: number | null
  expired: boolean
}

export interface AdminKeyCreatePayload {
  name: string
  role: string
  org_id?: string
  ttl_seconds?: number
}

export interface TokenCreatePayload {
  name: string
  hostnames: string[]
  paths: string[]
  allowed_ips: string[]
  ttl_seconds?: number
  max_rps?: number
  daily_max_bytes?: number
  max_connections?: number
  allow_public?: boolean
  allow_server_side?: boolean
  allow_bind?: boolean
  allow_expose?: boolean
  allow_otel?: boolean
  topics?: string[]
  canary?: boolean
}

export interface TokenUpdatePayload {
  hostnames: string[]
  paths: string[]
  allowed_ips: string[]
  ttl_seconds?: number
  max_rps?: number
  daily_max_bytes?: number
  allow_public?: boolean
  allow_server_side?: boolean
  allow_bind?: boolean
  allow_expose?: boolean
  allow_otel?: boolean
  topics?: string[]
  canary?: boolean
}

/** One entry of the webhook inbox, as the list shows it. */
export interface InboxSummary {
  id: string
  timestamp: string
  method: string
  uri: string
  host: string | null
  status: number
  service: string | null
  body_bytes: number
  body_truncated: boolean
}

/** One entry opened: its headers and (Base64) body. */
export interface InboxDetail extends InboxSummary {
  headers: [string, string][]
  body: string | null
}

/** One client process listening for messages, and what it asked for. */
export interface Subscriber {
  instance_group: string | null
  service: string | null
  token_name: string | null
  connections: number
  topics: string[]
}

export interface Webhook {
  id: string
  name: string
  url: string
  events: string[]
  enabled: boolean
  created_at: number
  /** Delivery payload format: generic JSON or a ready-made chat message. */
  format: 'generic' | 'slack' | 'discord' | 'teams'
  /** True when deliveries are HMAC-signed (the secret itself is never returned). */
  signed: boolean
}

export interface WebhookDelivery {
  id: string
  webhook_id: string
  webhook_name: string
  event: string
  /** RFC3339 time of the first attempt. */
  timestamp: string
  success: boolean
  /** HTTP status of the last attempt (absent = the request never completed). */
  status?: number
  error?: string
  attempts: number
  duration_ms: number
  /** The exact payload sent (truncated for storage). */
  body: string
  created_at: number
}

export interface HistoryBucket {
  /** Period label: 2026-07-06, 2026-W27, 2026-07, or 2026. */
  period: string
  requests: number
  success: number
  failed: number
  bytes_sent: number
  bytes_received: number
  avg_ms: number
}

export interface UptimeDay {
  date: string
  up_secs: number
  degraded_secs: number
  down_secs: number
}

export interface UptimeEntry {
  name: string
  status: 'up' | 'degraded' | 'down'
  last_seen: number
  pct_today: number | null
  pct_7d: number | null
  pct_30d: number | null
  days: UptimeDay[]
}

export interface PasskeyInfo {
  id: string
  name: string
  created_at: number
  /** Signs in from the login page without a username. */
  usernameless?: boolean
}

export interface AuditEvent {
  ts: number
  timestamp: string
  event: string
  /** Who performed the action: username, 'aperio', 'system', or '-'. */
  actor: string
  actor_ip: string
  /** Organization the event belongs to (null = the implicit master org). The
   *  list is already server-filtered to the caller's effective org. */
  org_id?: string | null
  details: string
}

/** Search predicates for the audit log; every field is optional and they
 *  combine with AND. Dates are `YYYY-MM-DD` (UTC), `to` covering the whole
 *  day. An empty filter asks for the recent ring rather than a log search. */
export interface AuditFilter {
  q?: string
  event?: string
  actor?: string
  from?: string
  to?: string
  limit?: number
}

/** Renders a filter as a query string, dropping blank fields so an untouched
 *  form still asks the cheap, unfiltered question. */
export function auditQuery(filter?: AuditFilter): string {
  if (!filter) return ''
  const params = new URLSearchParams()
  for (const [key, value] of Object.entries(filter)) {
    const v = typeof value === 'number' ? String(value) : value?.trim()
    if (v) params.set(key, v)
  }
  const qs = params.toString()
  return qs ? `?${qs}` : ''
}

/** The server's settings document, every field present, nested by section
 *  (`{ cache: { enabled: true } }`). Credentials read as `********`. */
export type ServerSettings = Record<string, unknown>

/** What `GET /aperio/api/settings` answers. */
export interface SettingsPayload {
  settings: ServerSettings
  /** Paths whose change takes Admin in every organization and a recent
   *  sign-in. A path names a field or a whole section. */
  security_paths: string[]
  /** Paths holding a credential, read back as `********`; writing the mask
   *  back keeps the stored value. */
  secret_paths: string[]
  /** Paths read when the server starts. */
  restart_paths: string[]
  /** Restart paths changed since the server started. */
  restart_pending: string[]
}

/** What a settings change answers. */
export interface SettingsChange {
  settings: ServerSettings
  /** The paths the change moved. */
  changed: string[]
  restart_pending: string[]
}

/** Whether `path` falls under one of `prefixes` (a prefix names a field or
 *  a whole section), the rule the server applies to its special paths. */
export function pathIn(path: string, prefixes: string[]): boolean {
  return prefixes.some((p) => path === p || path.startsWith(`${p}.`))
}

/** One five-second slice of served traffic, from the server's own ring. */
export interface ActivityBucket {
  /** Unix seconds of the slice's start. */
  at: number
  total: number
  failed: number
}

export interface ActivitySeries {
  bucket_secs: number
  /** Oldest first, silent slices included. */
  buckets: ActivityBucket[]
}

/**
 * One decision in the proxy's chain, as the explain endpoint reports it.
 *
 * Said twice: `detail` is a finished English sentence for an API or CLI
 * caller, `code` + `params` are the same sentence as a name and its values,
 * which is what a screen with eight languages can render.
 */
export interface ExplainStep {
  stage: string
  verdict: 'decides' | 'passes' | 'skipped'
  detail: string
  /** Message name for `detail`; see `lib/explainMessages.ts`. */
  code: string
  /** The values `detail` interpolates. */
  params?: Record<string, unknown>
  setting?: string
  /** Set only when `setting` is prose rather than a config key. */
  setting_code?: string
}

/** The dry-run answer for a request nobody sent. */
export interface Explanation {
  hostname: string
  path: string
  method: string
  outcome: string
  summary: string
  summary_code: string
  summary_params?: Record<string, unknown>
  steps: ExplainStep[]
}

/** One maintenance flag: what is down, why, and until when. */
export interface MaintenanceEntry {
  hostname: string
  reason: string | null
  /** Unix seconds when it lifts by itself; null = until turned off. */
  until: number | null
  /** Unix seconds when it was set, and by whom. */
  since: number
  actor: string
}

export type Role = 'viewer' | 'operator' | 'admin'

export interface SessionInfo {
  expires_in_seconds: number
  username: string
  role: Role
  /** True when the session's user has TOTP two-factor auth enabled. */
  totp: boolean
  /** True when the caller is the server admin (`*` Admin): the built-in
   *  `aperio` account, or a named user granted it. Gates the
   *  organization-management and server-global screens, and is the only one
   *  who may grant `*`. */
  server_admin: boolean
  /** The organization the session currently views (`master` or a child id). */
  selected_org: string
  /** Every organization a grant on this account reaches, with the role held
   *  there. One entry means there is nothing to switch to. */
  orgs: ReachableOrg[]
}

/** One organization the session may switch into. */
export interface ReachableOrg {
  /** `master`, or the child id. */
  id: string
  name: string
  custom_name: string | null
  role: Role
  /** What the role held there may do with the organization's public
   *  listeners, within the ports the server admin allocated to it. */
  expose_actions?: ExposeAction[]
}

export type ExposeAction =
  | 'read'
  | 'create'
  | 'update'
  | 'enable'
  | 'disable'
  | 'delete'
  | 'disconnect'

/** One `(organization, role)` pair on a dashboard user. `org` is `master`,
 *  `*` for every organization, or a child id. */
export interface UserGrant {
  org: string
  role: Role
  /** The identity provider's group this grant was mapped from, when it was
   *  not written by hand; the map takes it back when the group is gone. */
  source?: string | null
}

/** An organization as listed for the master super-admin. */
export interface Organization {
  oidc?: { issuer: string; client_id: string; allowed_emails: string[]; default_role: Role | null; group_grants: string[]; secret_configured: boolean } | null
  /** `master` for the implicit master org, otherwise a child org UUID. */
  id: string
  /** The handle: a-z, 0-9 and `_`, fixed at creation. What `payments@postgres`
   *  and an `expose:` rule name. */
  name: string
  /** What to call it on screen. Free text, editable, absent = show the handle. */
  custom_name?: string | null
  /** True for the implicit master organization. */
  master: boolean
  /** Unix seconds of creation (absent for master). */
  created_at?: number
  /** Number of dashboard users in this org. */
  users: number
  /** Number of API tokens in this org. */
  tokens: number
  /** Hostname patterns this org may claim (empty = unrestricted). Absent for
   *  master, which is never fenced. */
  hostnames?: string[]
  /** A name inside the fence whose root is this organization's dashboard. */
  panel_hostname?: string | null
}

export interface OrgQuota {
  max_clients?: number
  max_tokens?: number
  max_users?: number
  max_bytes_month?: number
}

export interface CacheTierStats {
  enabled?: boolean
  entries: number
  bytes: number
  hits: number
  misses: number
  revalidated: number
  hit_ratio: number
}

export interface SelfHealth {
  uptime_seconds: number
  connected_clients: number
  rss_bytes: number | null
  store_bytes: number
  cache: CacheStats
}

export interface CacheStats {
  entries: number
  bytes: number
  hits: number
  misses: number
  revalidated?: number
  hit_ratio: number
  memory?: CacheTierStats
  persistent?: CacheTierStats | null
}

export interface OrgOidcPayload {
  issuer: string
  client_id: string
  client_secret: string
  allowed_emails: string[]
  /** What an email with no record is granted here at its first login:
   *  `admin` (the default), `operator`, `viewer`, or `none`. */
  default_role?: string
  /** What each value of the provider's groups claim means here, `group=role`. */
  group_grants?: string[]
}

/** One armed autoscaling record, with the live state of its pool. */
export interface ScalingRecord {
  /** `org|hostname|path`, the bind this record protects. */
  id: string
  hostname: string
  path: string | null
  /** Endpoint the server calls when this bind needs capacity. */
  url: string
  /** Whether the call carries a bearer secret (the secret is never returned). */
  authenticated: boolean
  /** 0 = scale to zero: a request may cold start the service. */
  min: number
  /** Ceiling the server never asks to exceed (0 = cold starts only). */
  max: number
  cold_start_secs: number
  target_utilization: number
  window_secs: number
  cooldown_secs: number
  /** Tokens that armed it; the record disarms when the last one is gone. */
  owners: number
  created_at: number
  last_seen: number
  /** True once the breaker tripped after repeated failures. */
  disarmed: boolean
  /** Clients currently able to serve the bind. */
  instances: number
  /** Sum of their announced concurrency limits (0 = not measurable). */
  capacity: number
  inflight: number
  utilization: number
}

export interface OrgUsage {
  org_id: string
  month: string
  requests: number
  bytes: number
  clients: number
  tokens: number
  users: number
  quota: {
    max_clients: number | null
    max_tokens: number | null
    max_users: number | null
    max_bytes_month: number | null
  } | null
  /** The org's hostname allowlist (empty = unrestricted). */
  hostnames: string[]
  /** The org's panel hostname; for master, the server's own. */
  panel_hostname?: string | null
}

export interface DashboardUser {
  id: string
  username: string
  /** The role at home; `grants` is what decides anything. */
  role: Role
  created_at: number
  enabled: boolean
  /** True when this user has TOTP two-factor auth enabled. */
  totp: boolean
  /** Home organization (`null` = master): where the account is managed. */
  org_id: string | null
  /** What this user may do, per organization. */
  grants: UserGrant[]
  /** Signs in through the identity provider only: no password. */
  sso: boolean
}

export interface LiveSession {
  /** Hashed-token id, usable for revocation, useless for hijacking. */
  id: string
  username: string
  role: string
  /** Set for visitor-password sessions scoped to one host. */
  scope_host?: string | null
  ip?: string | null
  user_agent?: string | null
  created_at: number
  expires_at: number
  /** True for the caller's own session. */
  current: boolean
}

export class ApiError extends Error {
  readonly status: number
  readonly code?: string
  readonly fields: { field: string; message: string }[]

  constructor(status: number, message: string) {
    let parsed: { code?: string; message?: string; errors?: { field: string; message: string }[] } = {}
    try { parsed = JSON.parse(message) ?? {} } catch { /* Legacy endpoints return plain text. */ }
    const fields = Array.isArray(parsed.errors) ? parsed.errors : []
    super(parsed.message || (fields.length ? fields.map((e) => `${e.field}: ${e.message}`).join('\n') : message) || `HTTP ${status}`)
    this.status = status
    this.code = parsed.code
    this.fields = fields
  }
}

async function send(path: string, init?: RequestInit): Promise<Response> {
  const res = await fetch(`/aperio/api${path}`, init)
  // The session middleware answers expired sessions with a redirect to the
  // login page; navigate there instead of trying to parse HTML as JSON. The
  // server's redirect parameter points at the API endpoint that happened to
  // hit the expiry, replace it with the dashboard page the user is actually
  // on, so a successful login lands back there instead of on raw JSON.
  if (res.redirected && new URL(res.url).pathname === '/aperio/auth') {
    const here = `${window.location.pathname}${window.location.search}`
    window.location.assign(`/aperio/auth?redirect=${encodeURIComponent(here)}`)
    throw new ApiError(401, 'session expired')
  }
  if (!res.ok) throw new ApiError(res.status, await res.text())
  return res
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  return (await send(path, init)).json() as Promise<T>
}

/** Fire-and-forget mutation; the response body (if any) is ignored. */
async function mutate(path: string, init?: RequestInit): Promise<void> {
  await send(path, init)
}

function json(method: string, body: unknown): RequestInit {
  return {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  }
}

/** A client-less static route (the `routes:` section): a hostname/path that
 * resolves to a server-produced redirect or fixed response, no client behind it. */
export interface TopoStaticRoute {
  hostname: string | null
  path: string | null
  action: 'redirect' | 'respond'
  target: string | null
  status: number
}

/** An experimental public TCP expose port. The shared key is never sent; only
 * whether a connected client currently serves it. */
export interface TopoExpose {
  id: string
  org_id: string
  tunnel: string
  address: string
  state: string
  error: string | null
  port: number
  protocol: string
  served: boolean
  served_by: string | null
}

/** A hostname/path a token may bind but that no live client currently serves,
 * declared (granted) yet offline. */
export interface TopoOffline {
  bind: string
  kind: 'hostname' | 'path'
  token_name: string
}

/** The routing map: live tunnel clients plus the client-less routing the server
 * owns (static routes + expose ports; master organization only) and the
 * token-granted binds no client currently serves. */
/** One client-to-client dependency: a machine that dials a tunnel another
 * client declares. Identified by the address it dialed from, because a
 * `aperio-client bind` consumer is not a registered client and has no id. */
export interface TopoConsumer {
  from_ip: string
  to_client: string
  tunnel: string | null
  token_name: string
  active: number
  total: number
  last_seen: number
}

export interface TopologyGraph {
  clients: ClientDetail[]
  routes: TopoStaticRoute[]
  exposes: TopoExpose[]
  offline: TopoOffline[]
  consumers: TopoConsumer[]
}

/** One tunnel declared by a connected client, as the dashboard lists it. */
export interface DeclaredTunnel {
  /** Handle a binder addresses, unique within the organization. */
  name: string
  /** What the declaring client calls it on screen, when it named one. */
  custom_name?: string | null
  /** Organization that owns it; absent for the master organization. */
  org?: string | null
  /** `tcp`, `udp`, or `tcp/udp` for a tunnel that serves both. */
  protocol: string
  /** Address the declaring client dials locally. */
  target: string
  client_id: string | null
  /** What that client calls itself, when it named a service. */
  client_name?: string | null
  /** How many connections of that client process announce it. */
  paths: number
  /** True when at least one of them can serve a bind right now. */
  available: boolean
  encrypt: boolean
  idle_timeout: number | null
  token_name: string | null
}

export type ExposeProtocol = 'tcp' | 'udp'
export interface ExposeListener { address: string; port: number; protocol: ExposeProtocol }
export type ExposeLimits = {
  protocol: 'tcp'; max_connections: number; open_timeout_secs: number; drain_timeout_secs: number
  ingress_bytes_per_second: number; egress_bytes_per_second: number
} | {
  protocol: 'udp'; max_sessions: number; max_sessions_per_ip: number; idle_timeout_secs: number
  max_datagram_bytes: number; queue_packets: number; queue_bytes: number; new_sessions_per_second: number
  ingress_bytes_per_second: number; egress_bytes_per_second: number
}
export interface ExposeSpec {
  org_id: string; tunnel: string; listener: ExposeListener; enabled: boolean
  limits: ExposeLimits; allowed_ips: string[]; advertised_host?: string | null
  /** The token whose clients alone may serve it: one a client opened itself. */
  declared_by?: string
}
export interface ExposeResource { id: string; revision: number; source: 'api'; spec: ExposeSpec }
export interface ExposeView extends ExposeResource {
  state: 'disabled' | 'binding' | 'listening' | 'draining' | 'suspended' | 'failed'
  target_state: 'waiting' | 'ready' | 'unavailable' | 'incompatible'
  served_by: string | null; error: string | null; sessions: number
  up_bytes: number; down_bytes: number; up_packets: number; down_packets: number; drops: Record<string, number>
}
export interface ExposePolicy {
  org_id: string; revision: number
  allocations: (Omit<ExposeListener, 'port'> & { first_port: number; last_port: number })[]
  reserved: ExposeListener[]
  max_rules: number; max_tcp_connections: number; max_udp_sessions: number
  ingress_bytes_per_second: number; egress_bytes_per_second: number
}
export interface ExposeItem { resource: ExposeView; actions: ExposeAction[]; policy: ExposePolicy | null }
export interface ExposePage {
  items: ExposeItem[]; total: number; volatile: boolean; history_error: string | null; store_error: string | null
}
export interface ExposeSession {
  id: string; expose_id: string; org_id: string; revision: number; protocol: ExposeProtocol
  peer: string; client_id: string; target: string; started_at: number
  up_bytes: number; down_bytes: number; up_packets: number; down_packets: number
  idle_seconds: number; ended_at: number | null; reason: string | null
}
export const exposeApi = {
  list: (query: { offset?: number; org?: string; protocol?: string; search?: string; sort?: string; descending?: boolean; client?: string } = {}) => {
    const params = new URLSearchParams()
    for (const [key, value] of Object.entries(query)) if (value !== undefined && value !== '') params.set(key, String(value))
    return request<ExposePage>(`/exposes?${params}`)
  },
  detail: (id: string) => request<ExposeView>(`/exposes/${encodeURIComponent(id)}`),
  create: (id: string, spec: ExposeSpec) => request<ExposeResource>('/exposes', json('POST', { id, spec })),
  update: (id: string, revision: number, spec: ExposeSpec) => request<ExposeResource>(`/exposes/${encodeURIComponent(id)}`, json('PUT', { revision, spec })),
  remove: (id: string, revision: number) => mutate(`/exposes/${encodeURIComponent(id)}`, json('DELETE', { revision })),
  action: (id: string, revision: number, action: string, options: { session_id?: string; drain_seconds?: number } = {}) =>
    request<ExposeResource>(`/exposes/${encodeURIComponent(id)}/actions`, json('POST', { revision, action, ...options })),
  sessions: (id: string, history = false, offset = 0) => request<{ total: number; items: ExposeSession[] }>(`/exposes/${encodeURIComponent(id)}/sessions?history=${history}&offset=${offset}`),
  events: (id: string, offset = 0) => request<{ total: number; items: AuditEvent[] }>(`/exposes/${encodeURIComponent(id)}/events?offset=${offset}`),
  policies: () => request<ExposePolicy[]>('/exposes/policies'),
  setPolicy: (policy: ExposePolicy) => request<ExposePolicy>(`/exposes/policies/${encodeURIComponent(policy.org_id)}`, json('PUT', policy)),
}

export type ModuleMode = 'enabled' | 'on-demand' | 'disabled'
export type ModuleLifecycle = 'active' | 'on-demand' | 'disabled' | 'dormant' | 'faulted'

export interface ModuleRowAction {
  label: string
  method: string
  endpoint: string
  min_role?: string
  confirm?: boolean
}

export interface ModuleDeclarativeView {
  list_endpoint: string
  detail_endpoint?: string | null
  clear_endpoint?: string | null
  columns: string[]
  row_actions?: ModuleRowAction[]
}

export interface ModuleUiSpec {
  placement: 'nav-page' | 'settings-pane' | 'tools-pane'
  label: string
  icon?: string
  min_role?: string
  kind: 'declarative' | 'esm' | 'iframe'
  entry?: string | null
  view?: ModuleDeclarativeView | null
}

export interface ModuleUiSlotSpec {
  slot: string
  title: string
  schema?: Record<string, unknown> | null
  endpoint?: string | null
  kind?: 'declarative' | 'esm' | 'iframe'
  entry?: string | null
}

export interface ModuleView {
  id: string
  version: string
  category: string
  description: string
  tier: string
  source: string
  state: ModuleLifecycle
  requires: string[]
  fault?: string | null
  path?: string | null
  sha256?: string | null
  ui?: ModuleUiSpec | null
  ui_slots?: ModuleUiSlotSpec[]
  settings_schema?: Record<string, unknown> | null
  i18n?: Record<string, Record<string, string>>
}

export interface CapabilitiesPayload {
  core_version: string
  abi_version: number
  active: string[]
  on_demand: string[]
  disabled: string[]
  modules: ModuleView[]
  /** Ids built into the server (once modules): always available. */
  built_in?: string[]
}

export interface PendingModuleRequest {
  module_id: string
  client: string
  count: number
}

export interface ModulesInventory {
  abi_version: number
  modules_dir: string
  /** Where the modules that came with the server are, when any did. */
  shipped_dir?: string
  allow_unsigned: boolean
  modules: ModuleView[]
  pending_requests: PendingModuleRequest[]
}

/**
 * Where a module's own API lives. Its root is served without a trailing slash,
 * so `/`, which is how a manifest spells the root, adds nothing: with the
 * slash the server answers 404.
 */
export function modulePath(moduleId: string, subPath: string): string {
  const clean = subPath.replace(/^\/+/, '')
  const sep = clean === '' || clean.startsWith('?') ? '' : '/'
  return `/modules/${encodeURIComponent(moduleId)}${sep}${clean}`
}

export const api = {
  stats: () => request<ServerStats>('/stats'),
  declaredTunnels: () => request<DeclaredTunnel[]>('/tunnels'),
  // The webhook inbox. Through `request` like everything else, so an expired
  // session redirects to the login page here too instead of leaving the pane
  // silently empty.
  inbox: () => request<InboxSummary[]>('/modules/inbox'),
  inboxEntry: (id: string) => request<InboxDetail>(`/modules/inbox/${encodeURIComponent(id)}`),
  inboxRefire: (id: string) =>
    request<{ status: number }>(`/modules/inbox/${encodeURIComponent(id)}/refire`, {
      method: 'POST',
    }),
  inboxDelete: (id: string) =>
    mutate(`/modules/inbox/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  inboxClear: () => mutate('/modules/inbox', { method: 'DELETE' }),
  uptime: () => request<UptimeEntry[]>('/modules/analytics/uptime'),
  topology: () => request<TopologyGraph>('/topology'),
  routeTrends: () => request<unknown[]>('/modules/analytics/route-trends'),
  slowEndpoints: () => request<unknown[]>('/modules/analytics/slow-endpoints'),
  statsHistory: (q: { unit?: string; count?: number; from?: string; to?: string }) => {
    const params = new URLSearchParams()
    if (q.from) {
      params.set('from', q.from)
      if (q.to) params.set('to', q.to)
    } else {
      if (q.unit) params.set('unit', q.unit)
      if (q.count) params.set('count', String(q.count))
    }
    return request<HistoryBucket[]>(`/stats/history?${params.toString()}`)
  },
  /** Public liveness probe (outside /api, no session needed). */
  health: async () => {
    const res = await fetch('/aperio/health')
    if (!res.ok) throw new ApiError(res.status, await res.text())
    return res.json() as Promise<{ version: string; protocol: number }>
  },
  logs: () => request<RequestLog[]>('/logs'),
  session: () => request<SessionInfo>('/session'),
  users: () => request<DashboardUser[]>('/users'),
  stageStats: () => request<RouteStageStats[]>('/modules/analytics/stage-stats'),
  sessions: () => request<LiveSession[]>('/sessions'),
  revokeSession: (id: string) => mutate(`/sessions/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  clearSessions: () => request<{ ended: number }>('/sessions', { method: 'DELETE' }),
  totpSetup: () =>
    request<{ secret: string; otpauth_url: string }>('/me/totp/setup', { method: 'POST' }),
  totpEnable: (code: string) =>
    request<{ recovery_codes: string[] }>('/me/totp/enable', json('POST', { code })),
  totpDisable: (code: string) => request<{ status: string }>('/me/totp', json('DELETE', { code })),
  totpAdminReset: (id: string) =>
    mutate(`/users/${encodeURIComponent(id)}/totp`, { method: 'DELETE' }),
  passkeys: () => request<PasskeyInfo[]>('/me/passkeys'),
  passkeyRegisterStart: () =>
    request<{ ceremony_id: string; challenge: { publicKey: never } }>(
      '/me/passkeys/register/start',
      { method: 'POST' },
    ),
  passkeyRegisterFinish: (payload: { ceremony_id: string; name?: string; credential: unknown
    usernameless?: boolean }) =>
    mutate('/me/passkeys/register/finish', json('POST', payload)),
  passkeyDelete: (id: string) =>
    mutate(`/me/passkeys/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  createUser: (payload: {
    username: string
    password?: string
    role?: Role
    grants?: UserGrant[]
  }) => request<DashboardUser>('/users', json('POST', payload)),
  updateUser: (
    id: string,
    payload: { role?: Role; enabled?: boolean; password?: string; grants?: UserGrant[] },
  ) => mutate(`/users/${encodeURIComponent(id)}`, json('PUT', payload)),
  deleteUser: (id: string) => mutate(`/users/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  cacheStats: () => request<CacheStats>('/cache/stats'),
  selfHealth: () => request<SelfHealth>('/self-health'),
  purgeCache: (payload: {
    hostname?: string
    path_prefix?: string
    surrogate_key?: string
    tier?: 'all' | 'memory' | 'persistent'
  }) => request<{ removed: number }>('/cache/purge', json('POST', payload)),
  requestDetail: (id: string) => request<CapturedRequest>(`/requests/${encodeURIComponent(id)}`),
  replayRequest: (id: string) =>
    request<ReplayResult>(`/requests/${encodeURIComponent(id)}/replay`, { method: 'POST' }),
  clientConfig: (id: string, service = 0) =>
    request<ClientConfigView>(
      `/clients/${encodeURIComponent(id)}/config?service=${service}`,
    ),
  /** JSON Schema of a configuration file, driving the config builder. */
  configSchema: (kind: 'client' | 'server') =>
    request<JsonSchema>(`/config/schema/${kind}`),
  setClientEnabled: (id: string, enabled: boolean, service = 0) =>
    mutate(
      `/clients/${encodeURIComponent(id)}/enabled?service=${service}`,
      json('POST', { enabled }),
    ),
  tokens: () => request<TokenView[]>('/tokens'),
  createToken: (payload: TokenCreatePayload) =>
    request<{ token: string }>('/tokens', json('POST', payload)),
  updateToken: (id: string, payload: TokenUpdatePayload) =>
    mutate(`/tokens/${encodeURIComponent(id)}`, json('PUT', payload)),
  revokeToken: (id: string) => mutate(`/tokens/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  adminKeys: () => request<AdminKeyView[]>('/admin-keys'),
  createAdminKey: (payload: AdminKeyCreatePayload) =>
    request<{ key: string }>('/admin-keys', json('POST', payload)),
  revokeAdminKey: (id: string) =>
    mutate(`/admin-keys/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  webhooks: () => request<Webhook[]>('/modules/webhooks'),
  createWebhook: (payload: {
    name: string
    url: string
    events: string[]
    secret?: string
    format?: string
  }) =>
    mutate('/modules/webhooks', json('POST', payload)),
  deleteWebhook: (id: string) => mutate(`/modules/webhooks/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  webhookDeliveries: () => request<WebhookDelivery[]>('/modules/webhooks/deliveries'),
  /** Sends one synthetic event through the real delivery path and reports
   *  what the receiver answered. One attempt, no retries. */
  testWebhook: (id: string) =>
    request<{
      ok: boolean
      status: number | null
      error: string | null
      duration_ms: number
    }>(`/modules/webhooks/${encodeURIComponent(id)}/test`, { method: 'POST' }),
  redeliverWebhook: (id: string) =>
    mutate(`/modules/webhooks/deliveries/${encodeURIComponent(id)}/redeliver`, { method: 'POST' }),
  audit: (filter?: AuditFilter) => request<AuditEvent[]>(`/audit${auditQuery(filter)}`),
  /** `range` picks the span and its slice width: 15m / 2h / 1d. */
  activity: (range: '15m' | '2h' | '1d' = '15m') =>
    request<ActivitySeries>(`/activity?range=${range}`),
  maintenance: () => request<MaintenanceEntry[]>('/modules/maintenance'),
  explain: (hostname: string) =>
    request<Explanation>(`/explain?hostname=${encodeURIComponent(hostname)}`),
  scaling: () => request<ScalingRecord[]>('/scaling'),
  disarmScaling: (id: string) => mutate(`/scaling/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  settings: () => request<SettingsPayload>('/settings'),
  updateSettings: (settings: ServerSettings) =>
    request<SettingsChange>('/settings', json('PUT', settings)),
  createShareLink: (payload: { hostname: string; path?: string; ttl_seconds?: number }) =>
    request<{ id: string; url: string; token: string; expires_at: number | null }>(
      '/share',
      json('POST', payload),
    ),
  setMaintenance: (
    hostname: string,
    enabled: boolean,
    extra?: { reason?: string; ttl_seconds?: number },
  ) => mutate('/modules/maintenance', json('POST', { hostname, enabled, ...extra })),
  subscribers: () => request<Subscriber[]>('/subscribers'),
  publish: (payload: { topic: string; payload?: string; qos?: number }) =>
    request<{ topic: string; qos: number; clients: number; connections: number }>(
      '/publish',
      json('POST', payload),
    ),
  orgs: () => request<Organization[]>('/orgs'),
  createOrg: (name: string, hostnames: string[], customName?: string, panelHostname?: string) =>
    request<Organization>(
      '/orgs',
      json('POST', {
        name,
        hostnames,
        ...(customName ? { custom_name: customName } : {}),
        ...(panelHostname ? { panel_hostname: panelHostname } : {}),
      }),
    ),
  setOrgPanel: (id: string, hostname: string | null) =>
    request<{ id: string; panel_hostname: string | null }>(
      `/orgs/${encodeURIComponent(id)}/panel`,
      json('PUT', { hostname: hostname ?? '' }),
    ),
  setOrgCustomName: (id: string, customName: string | null) =>
    mutate(`/orgs/${encodeURIComponent(id)}/custom-name`, json('PUT', { custom_name: customName })),
  setOrgHostnames: (id: string, hostnames: string[]) =>
    request<{ id: string; name: string; hostnames: string[] }>(
      `/orgs/${encodeURIComponent(id)}/hostnames`,
      json('PUT', { hostnames }),
    ),
  deleteOrg: (id: string) => mutate(`/orgs/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  setOrgQuota: (id: string, quota: OrgQuota) =>
    mutate(`/orgs/${encodeURIComponent(id)}/quota`, json('PUT', quota)),
  orgUsage: (id: string) => request<OrgUsage>(`/orgs/${encodeURIComponent(id)}/usage`),
  setOrgOidc: (id: string, oidc: OrgOidcPayload) =>
    request<{ id: string; configured: boolean }>(
      `/orgs/${encodeURIComponent(id)}/oidc`,
      json('PUT', oidc),
    ),
  selectOrg: (id: string) => request<{ selected: string }>('/orgs/select', json('POST', { id })),
  capabilities: () => request<CapabilitiesPayload>('/capabilities'),
  modules: () => request<ModulesInventory>('/modules'),
  setModuleMode: (id: string, mode: ModuleMode) =>
    request<{ id: string; mode: string; active: boolean }>(
      `/modules/${encodeURIComponent(id)}/mode`,
      json('POST', { mode }),
    ),
  moduleRequest: <T = unknown>(moduleId: string, subPath: string, init?: RequestInit) => {
    return request<T>(modulePath(moduleId, subPath), init)
  },
}

/** Ends the dashboard session. Lives at /aperio/auth/logout (outside the /api
 *  namespace), so it bypasses the `send` helper's `/aperio/api` prefix. */
export async function logout(): Promise<void> {
  await fetch('/aperio/auth/logout', { method: 'POST' })
}

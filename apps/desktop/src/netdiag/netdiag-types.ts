// 与 Rust `crates/netdiag/src/models.rs` serde 结构一一对应。

export interface TcpPingResult {
  host: string;
  port: number;
  reachable: boolean;
  latency_ms: number | null;
  error: string | null;
  timestamp: number;
}

export interface PingResult {
  host: string;
  sent: number;
  received: number;
  loss_percent: number;
  min_ms: number | null;
  avg_ms: number | null;
  max_ms: number | null;
  jitter_ms: number | null;
  samples_ms: number[];
  method: string;
  error: string | null;
  timestamp: number;
}

export interface DnsLookupResult {
  domain: string;
  record_type: string;
  server: string;
  values: string[];
  latency_ms: number;
  error: string | null;
}

export interface HttpTimingWaterfall {
  dns_ms: number;
  tcp_ms: number;
  tls_ms: number | null;
  ttfb_ms: number;
  transfer_ms: number;
  total_ms: number;
  resolved_ip: string;
  status_code: number;
}

export interface TlsCertReport {
  subject: string;
  issuer: string;
  valid_from: string;
  valid_until: string;
  days_remaining: number;
  san_domains: string[];
  negotiated_protocol: string;
  alpn: string | null;
}

export interface CorsDiagnoseReport {
  allowed: boolean;
  allow_origin: string | null;
  allow_methods: string | null;
  allow_headers: string | null;
  allow_credentials: boolean | null;
  issues: string[];
}

export interface QuickDiagnoseReport {
  target_host: string;
  target_port: number;
  dns_ips: string[];
  ip_location: string | null;
  tcp_check: TcpPingResult;
  tls_check: TlsCertReport | null;
  summary: string;
}

export interface SubnetInfo {
  cidr: string;
  network: string;
  netmask: string;
  broadcast: string;
  first_usable: string;
  last_usable: string;
  total_hosts: number;
  usable_hosts: number;
}

export interface LocalInterface {
  name: string;
  addresses: string[];
}

export interface IpInfoReport {
  local_interfaces: LocalInterface[];
  public_ip: string | null;
  public_ip_error: string | null;
}

export interface LocalPort {
  protocol: string;
  address: string;
  port: number;
  state: string;
  pid: number | null;
  process: string;
}

export interface UdpProbeResult {
  target: string;
  sent_bytes: number;
  reply: string | null;
  reply_hex: string | null;
  latency_ms: number | null;
  error: string | null;
}

export interface TraceHop {
  hop: number;
  ip: string;
  latency_ms: number | null;
  raw: string;
}

export interface TcpMessage {
  direction: string;
  payload: string;
  hex: string;
  timestamp: number;
}

export interface TcpClientEvent {
  id: string;
  message: TcpMessage;
}

export interface ScanStreamEvent {
  taskId: string;
  result: TcpPingResult | null;
  done: boolean;
  totalHosts: number | null;
  error: string | null;
}

export interface WebhookRecord {
  id: string;
  timestamp: number;
  method: string;
  path: string;
  query: string;
  headers: [string, string][];
  body: string;
  remote_addr: string;
}

export interface WebhookStatus {
  running: boolean;
  port: number;
  status_code: number;
  body: string;
  records: WebhookRecord[];
}

export interface NetDiagPrefill {
  host: string;
  port: number;
  label?: string;
  autoRun?: boolean;
  nonce: number;
}

export type PortProbeState = "open" | "refused" | "timeout" | "error";

export interface PortAliveItem {
  port: number;
  state: PortProbeState;
  latency_ms: number | null;
  detail: string | null;
}

export interface HostAliveReport {
  host: string;
  resolved_ip: string | null;
  alive: boolean;
  evidence: string;
  open_ports: number[];
  refused_ports: number[];
  timeout_ports: number[];
  arp_mac: string | null;
  items: PortAliveItem[];
  summary: string;
}

// ---- HTTP 接口调试（完整版）----

export interface HttpKvItem {
  key: string;
  value: string;
  enabled: boolean;
  description?: string | null;
}

export type HttpBodyIR =
  | { type: "None" }
  | { type: "Json"; data: string }
  | { type: "Raw"; data: { content: string; content_type: string } }
  | { type: "FormUrlEncoded"; data: HttpKvItem[] }
  | { type: "Binary"; data: string };

export type HttpAuthIR =
  | { type: "None" }
  | { type: "Bearer"; token: string }
  | { type: "Basic"; username: string; password: string }
  | { type: "ApiKey"; key: string; value: string; add_to: string };

export interface HttpRequestOptions {
  timeout_ms: number;
  follow_redirects: boolean;
  verify_ssl: boolean;
  proxy_url?: string | null;
  virtual_hosts: { domain: string; ip: string; enabled: boolean }[];
}

export interface HttpRequestIR {
  id: string;
  name: string;
  method: string;
  url: string;
  query: HttpKvItem[];
  headers: HttpKvItem[];
  body: HttpBodyIR;
  auth: HttpAuthIR;
  options: HttpRequestOptions;
}

export interface HttpResponseSnapshot {
  id: string;
  request_id: string;
  request_name: string;
  method: string;
  url: string;
  status: number;
  status_text: string;
  duration_ms: number;
  size_bytes: number;
  headers: HttpKvItem[];
  cookies: HttpKvItem[];
  body: string;
  content_type: string;
  created_at: string;
  error?: string | null;
  is_binary?: boolean;
  body_hex_preview?: string | null;
  decode_warning?: string | null;
}

export interface HttpFolder {
  id: string;
  name: string;
  parent_id: string;
}

export interface StoredHttpRequest {
  id: string;
  folder_id: string;
  name: string;
  ir_json: string;
}

export interface HttpCollection {
  version: number;
  name: string;
  folders: HttpFolder[];
  requests: StoredHttpRequest[];
}

export interface HttpEnvVar {
  key: string;
  value: string;
  secret: boolean;
}

export interface HttpEnvironment {
  id: string;
  name: string;
  variables: HttpEnvVar[];
}

export interface HttpEnvironmentFile {
  version: number;
  active_id: string;
  environments: HttpEnvironment[];
}

export interface HttpWorkspaceSnapshot {
  workspace_dir: string;
  collection: HttpCollection;
  environments: HttpEnvironmentFile;
  history: HttpResponseSnapshot[];
}

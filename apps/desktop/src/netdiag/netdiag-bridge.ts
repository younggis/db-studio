/**
 * Frontend IPC bridge for Tauri native `netdiag` commands.
 * Follows the same `__TAURI_INTERNALS__.invoke` + `transformCallback` Channel pattern as `remote-bridge.ts`.
 */

import type {
  CorsDiagnoseReport,
  DnsLookupResult,
  HostAliveReport,
  HttpCollection,
  HttpEnvironmentFile,
  HttpFolder,
  HttpRequestIR,
  HttpResponseSnapshot,
  HttpTimingWaterfall,
  HttpWorkspaceSnapshot,
  IpInfoReport,
  LocalPort,
  PingResult,
  QuickDiagnoseReport,
  ScanStreamEvent,
  StoredHttpRequest,
  SubnetInfo,
  TcpClientEvent,
  TcpPingResult,
  TlsCertReport,
  TraceHop,
  UdpProbeResult,
  WebhookRecord,
  WebhookStatus,
} from "./netdiag-types";

type TauriInternals = {
  invoke?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
  transformCallback?: (cb: (msg: unknown) => void, once?: boolean) => number;
  unregisterCallback?: (id: number) => void;
};

function getInternals(): TauriInternals | null {
  const w = window as unknown as {
    __TAURI_INTERNALS__?: TauriInternals;
    __TAURI__?: { core?: { invoke?: TauriInternals["invoke"] } };
  };
  if (w.__TAURI_INTERNALS__?.invoke) return w.__TAURI_INTERNALS__;
  if (w.__TAURI__?.core?.invoke) return { invoke: w.__TAURI__.core.invoke };
  return null;
}

export function isTauriNetDiagAvailable(): boolean {
  return getInternals()?.invoke !== undefined;
}

async function invokeNetDiag<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const internals = getInternals();
  if (!internals?.invoke) {
    throw new Error("网络诊断工具箱需要通过 Tauri 桌面宿主运行。");
  }
  return internals.invoke<T>(cmd, args);
}

export class NetDiagChannel<T> {
  readonly id: number;
  private readonly internals: TauriInternals | null;
  private closed = false;

  constructor(onMessage: (message: T) => void) {
    this.internals = getInternals();
    if (this.internals?.transformCallback) {
      this.id = this.internals.transformCallback((raw: unknown) => {
        if (!this.closed) {
          onMessage(raw as T);
        }
      });
    } else {
      this.id = -1;
    }
  }

  toJSON(): string {
    return `__CHANNEL__:${this.id}`;
  }

  close(): void {
    this.closed = true;
    if (this.id >= 0) {
      this.internals?.unregisterCallback?.(this.id);
    }
  }
}

export const netdiagBridge = {
  tcping: (host: string, port: number, count: number) =>
    invokeNetDiag<TcpPingResult[]>("netdiag_tcping", { host, port, count }),

  ping: (host: string, count: number, timeoutMs = 1500) =>
    invokeNetDiag<PingResult>("netdiag_ping", { host, count, timeoutMs }),

  hostAlive: (host: string, ports?: number[], timeoutMs = 900) =>
    invokeNetDiag<HostAliveReport>("netdiag_host_alive", { host, ports, timeoutMs }),

  parseTargets: (input: string) =>
    invokeNetDiag<[string, number][]>("netdiag_parse_targets", { input }),

  batchPortScan: (targets: [string, number][], concurrency: number) =>
    invokeNetDiag<TcpPingResult[]>("netdiag_batch_port_scan", { targets, concurrency }),

  cidrScan: (
    cidr: string,
    port: number,
    concurrency: number,
    onEvent: NetDiagChannel<ScanStreamEvent>,
  ) => invokeNetDiag<string>("netdiag_cidr_scan", { cidr, port, concurrency, onEvent }),

  startMonitor: (
    host: string,
    port: number,
    intervalMs: number,
    onTick: NetDiagChannel<TcpPingResult>,
  ) => invokeNetDiag<string>("netdiag_start_monitor", { host, port, intervalMs, onTick }),

  stopTask: (id: string) => invokeNetDiag<boolean>("netdiag_stop_task", { id }),

  dnsLookup: (domain: string, recordType: string, server: string) =>
    invokeNetDiag<DnsLookupResult>("netdiag_dns_lookup", { domain, recordType, server }),

  dnsCompare: (domain: string, recordType: string) =>
    invokeNetDiag<DnsLookupResult[]>("netdiag_dns_compare", { domain, recordType }),

  tlsInspect: (target: string) =>
    invokeNetDiag<TlsCertReport>("netdiag_tls_inspect", { target }),

  httpWaterfall: (url: string) =>
    invokeNetDiag<HttpTimingWaterfall>("netdiag_http_waterfall", { url }),

  corsCheck: (url: string, origin: string, method: string, headers: string[]) =>
    invokeNetDiag<CorsDiagnoseReport>("netdiag_cors_check", { url, origin, method, headers }),

  ipInfo: () => invokeNetDiag<IpInfoReport>("netdiag_ip_info"),

  subnetCalc: (cidr: string) => invokeNetDiag<SubnetInfo>("netdiag_subnet_calc", { cidr }),

  localPorts: (filter: string) => invokeNetDiag<LocalPort[]>("netdiag_local_ports", { filter }),

  udpProbe: (target: string, payload: string, isHex: boolean, timeoutMs: number) =>
    invokeNetDiag<UdpProbeResult>("netdiag_udp_probe", { target, payload, isHex, timeoutMs }),

  traceroute: (host: string, onHop: NetDiagChannel<TraceHop>) =>
    invokeNetDiag<string>("netdiag_traceroute", { host, onHop }),

  quickDiagnose: (url: string) =>
    invokeNetDiag<QuickDiagnoseReport>("netdiag_quick_diagnose", { url }),

  quickDiagnoseHost: (host: string, port: number, timeoutMs = 2500) =>
    invokeNetDiag<QuickDiagnoseReport>("netdiag_quick_diagnose_host", { host, port, timeoutMs }),

  tcpConnect: (host: string, port: number, onMessage: NetDiagChannel<TcpClientEvent>) =>
    invokeNetDiag<string>("netdiag_tcp_connect", { host, port, onMessage }),

  tcpSend: (id: string, payload: string, isHex: boolean) =>
    invokeNetDiag<number>("netdiag_tcp_send", { id, payload, isHex }),

  tcpClose: (id: string) => invokeNetDiag<boolean>("netdiag_tcp_close", { id }),

  webhookStart: (
    port: number,
    status: number,
    body: string,
    bindAddr: string,
    onRecord: NetDiagChannel<WebhookRecord>,
  ) => invokeNetDiag<WebhookStatus>("netdiag_webhook_start", { port, status, body, bindAddr, onRecord }),

  webhookStop: () => invokeNetDiag<WebhookStatus>("netdiag_webhook_stop"),

  webhookStatus: () => invokeNetDiag<WebhookStatus>("netdiag_webhook_status"),

  webhookClear: () => invokeNetDiag<void>("netdiag_webhook_clear"),

  httpLoadWorkspace: () =>
    invokeNetDiag<HttpWorkspaceSnapshot>("netdiag_http_load_workspace"),

  httpSend: (request: HttpRequestIR, env?: Record<string, string>) =>
    invokeNetDiag<HttpResponseSnapshot>("netdiag_http_send", { request, env }),

  httpSaveFolder: (folder: HttpFolder) =>
    invokeNetDiag<HttpCollection>("netdiag_http_save_folder", { folder }),

  httpDeleteFolder: (folderId: string) =>
    invokeNetDiag<HttpCollection>("netdiag_http_delete_folder", { folderId }),

  httpSaveRequest: (item: StoredHttpRequest) =>
    invokeNetDiag<HttpCollection>("netdiag_http_save_request", { item }),

  httpDeleteRequest: (requestId: string) =>
    invokeNetDiag<HttpCollection>("netdiag_http_delete_request", { requestId }),

  httpSaveEnvironments: (environments: HttpEnvironmentFile) =>
    invokeNetDiag<HttpEnvironmentFile>("netdiag_http_save_environments", { environments }),

  httpClearHistory: () => invokeNetDiag<void>("netdiag_http_clear_history"),
};

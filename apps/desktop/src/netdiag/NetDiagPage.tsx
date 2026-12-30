import { useEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  Button,
  Card,
  Checkbox,
  Descriptions,
  Input,
  InputNumber,
  Select,
  Space,
  Table,
  Tabs,
  Tag,
  Typography,
  message,
} from "antd";
import {
  Activity,
  Globe,
  Network,
  Play,
  Radar,
  RefreshCw,
  Send,
  ShieldCheck,
  Square,
  Trash2,
  Webhook,
} from "lucide-react";
import {
  isTauriNetDiagAvailable,
  netdiagBridge,
  NetDiagChannel,
} from "./netdiag-bridge";
import type {
  CorsDiagnoseReport,
  DnsLookupResult,
  HostAliveReport,
  HttpTimingWaterfall,
  IpInfoReport,
  LocalPort,
  NetDiagPrefill,
  PingResult,
  QuickDiagnoseReport,
  ScanStreamEvent,
  SubnetInfo,
  TcpClientEvent,
  TcpMessage,
  TcpPingResult,
  TlsCertReport,
  TraceHop,
  UdpProbeResult,
  WebhookRecord,
  WebhookStatus,
} from "./netdiag-types";
import { HttpDebuggerPane } from "./HttpDebuggerPane";
import "./netdiag.css";

const { Text } = Typography;

const MAX_MONITOR_POINTS = 300;

function LatencySvgChart({ points }: { points: TcpPingResult[] }) {
  const width = 760;
  const height = 160;
  const padX = 42;
  const padY = 18;
  const valid = points.map((p, i) => ({ i, v: p.reachable ? (p.latency_ms ?? 0) : null }));
  const maxVal = Math.max(
    10,
    ...valid.map((p) => (p.v === null ? 0 : p.v)),
  );
  const innerW = width - padX - 16;
  const innerH = height - padY * 2;
  const xAt = (idx: number) =>
    points.length <= 1 ? padX : padX + (idx / (points.length - 1)) * innerW;
  const yAt = (val: number) => padY + innerH - (val / maxVal) * innerH;

  const polyline = valid
    .filter((p): p is { i: number; v: number } => p.v !== null)
    .map((p) => `${xAt(p.i).toFixed(1)},${yAt(p.v).toFixed(1)}`)
    .join(" ");

  return (
    <svg
      className="netdiag-svg-chart"
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      role="img"
      aria-label="TCPing 延迟趋势图"
    >
      {[0, 0.25, 0.5, 0.75, 1].map((t) => {
        const y = padY + innerH * (1 - t);
        return (
          <g key={t}>
            <line x1={padX} y1={y} x2={width - 16} y2={y} stroke="var(--wb-border, #e2e7e1)" strokeDasharray="3 3" />
            <text x={padX - 6} y={y + 4} textAnchor="end" fontSize="10" fill="var(--wb-text-muted, #66736a)">
              {(maxVal * t).toFixed(0)}ms
            </text>
          </g>
        );
      })}
      {polyline && (
        <polyline fill="none" stroke="var(--wb-brand, #315e87)" strokeWidth="2" points={polyline} />
      )}
      {valid.map((p) =>
        p.v === null ? (
          <circle key={p.i} cx={xAt(p.i)} cy={padY + innerH} r="3" fill="var(--wb-danger, #f53f3f)" />
        ) : (
          <circle key={p.i} cx={xAt(p.i)} cy={yAt(p.v)} r="2.2" fill="var(--wb-brand, #315e87)" />
        ),
      )}
    </svg>
  );
}

interface NetDiagPageProps {
  prefill?: NetDiagPrefill | null;
}

export function NetDiagPage({ prefill }: NetDiagPageProps) {
  const hostAvailable = isTauriNetDiagAvailable();
  const [activeTab, setActiveTab] = useState("connectivity");

  // 1. 连通性与监测
  const [quickTarget, setQuickTarget] = useState("127.0.0.1:5432");
  const [quickBusy, setQuickBusy] = useState(false);
  const [quickReport, setQuickReport] = useState<QuickDiagnoseReport | null>(null);

  const [tcpHost, setTcpHost] = useState("127.0.0.1");
  const [tcpPort, setTcpPort] = useState<number>(5432);
  const [tcpCount, setTcpCount] = useState<number>(4);
  const [tcpBusy, setTcpBusy] = useState(false);
  const [tcpResults, setTcpResults] = useState<TcpPingResult[]>([]);

  const [pingResult, setPingResult] = useState<PingResult | null>(null);
  const [pingBusy, setPingBusy] = useState(false);

  const [aliveHost, setAliveHost] = useState("127.0.0.1");
  const [aliveBusy, setAliveBusy] = useState(false);
  const [aliveReport, setAliveReport] = useState<HostAliveReport | null>(null);

  const [batchInput, setBatchInput] = useState("127.0.0.1:3306,5432,6379,27017");
  const [batchResults, setBatchResults] = useState<TcpPingResult[]>([]);
  const [batchBusy, setBatchBusy] = useState(false);

  const [cidrInput, setCidrInput] = useState("127.0.0.0/30");
  const [cidrPort, setCidrPort] = useState<number>(5432);
  const [cidrConcurrency, setCidrConcurrency] = useState<number>(32);
  const [cidrTaskId, setCidrTaskId] = useState<string | null>(null);
  const [cidrResults, setCidrResults] = useState<TcpPingResult[]>([]);
  const [cidrNote, setCidrNote] = useState("");
  const cidrChannelRef = useRef<NetDiagChannel<ScanStreamEvent> | null>(null);

  const [monitorInterval, setMonitorInterval] = useState<number>(1000);
  const [monitorTaskId, setMonitorTaskId] = useState<string | null>(null);
  const [monitorPoints, setMonitorPoints] = useState<TcpPingResult[]>([]);
  const monitorChannelRef = useRef<NetDiagChannel<TcpPingResult> | null>(null);

  // 2. HTTP 链路耗时
  const [httpUrl, setHttpUrl] = useState("https://example.com");
  const [httpBusy, setHttpBusy] = useState(false);
  const [httpReport, setHttpReport] = useState<HttpTimingWaterfall | null>(null);

  // 3. DNS / TLS / CORS
  const [dnsDomain, setDnsDomain] = useState("example.com");
  const [dnsType, setDnsType] = useState("A");
  const [dnsBusy, setDnsBusy] = useState(false);
  const [dnsResults, setDnsResults] = useState<DnsLookupResult[]>([]);

  const [tlsTarget, setTlsTarget] = useState("example.com:443");
  const [tlsBusy, setTlsBusy] = useState(false);
  const [tlsReport, setTlsReport] = useState<TlsCertReport | null>(null);

  const [corsUrl, setCorsUrl] = useState("https://example.com/api");
  const [corsOrigin, setCorsOrigin] = useState("http://localhost:5173");
  const [corsMethod, setCorsMethod] = useState("POST");
  const [corsHeaders, setCorsHeaders] = useState("content-type, authorization");
  const [corsBusy, setCorsBusy] = useState(false);
  const [corsReport, setCorsReport] = useState<CorsDiagnoseReport | null>(null);

  // 4. IP / 子网 / 端口
  const [ipReport, setIpReport] = useState<IpInfoReport | null>(null);
  const [ipBusy, setIpBusy] = useState(false);
  const [subnetCidr, setSubnetCidr] = useState("192.168.1.0/24");
  const [subnetInfo, setSubnetInfo] = useState<SubnetInfo | null>(null);
  const [portFilter, setPortFilter] = useState("");
  const [localPorts, setLocalPorts] = useState<LocalPort[]>([]);
  const [portsBusy, setPortsBusy] = useState(false);

  // 5. UDP / Trace / TCP
  const [udpTarget, setUdpTarget] = useState("127.0.0.1:53");
  const [udpPayload, setUdpPayload] = useState("ping");
  const [udpHex, setUdpHex] = useState(false);
  const [udpBusy, setUdpBusy] = useState(false);
  const [udpResult, setUdpResult] = useState<UdpProbeResult | null>(null);

  const [traceHost, setTraceHost] = useState("127.0.0.1");
  const [traceTaskId, setTraceTaskId] = useState<string | null>(null);
  const [traceHops, setTraceHops] = useState<TraceHop[]>([]);
  const traceChannelRef = useRef<NetDiagChannel<TraceHop> | null>(null);

  const [rawTcpHost, setRawTcpHost] = useState("127.0.0.1");
  const [rawTcpPort, setRawTcpPort] = useState<number>(5432);
  const [rawTcpId, setRawTcpId] = useState<string | null>(null);
  const [rawTcpSend, setRawTcpSend] = useState("hello");
  const [rawTcpHex, setRawTcpHex] = useState(false);
  const [rawTcpLogs, setRawTcpLogs] = useState<TcpMessage[]>([]);
  const rawTcpChannelRef = useRef<NetDiagChannel<TcpClientEvent> | null>(null);

  // 6. Webhook Echo
  const [whPort, setWhPort] = useState<number>(9090);
  const [whBind, setWhBind] = useState("127.0.0.1");
  const [whStatusCode, setWhStatusCode] = useState<number>(200);
  const [whBody, setWhBody] = useState('{"ok":true}');
  const [whStatus, setWhStatus] = useState<WebhookStatus | null>(null);
  const [whRecords, setWhRecords] = useState<WebhookRecord[]>([]);
  const [selectedWhId, setSelectedWhId] = useState<string | null>(null);
  const whChannelRef = useRef<NetDiagChannel<WebhookRecord> | null>(null);

  const activeTaskIdsRef = useRef<string[]>([]);

  useEffect(() => {
    const ids: string[] = [];
    if (cidrTaskId) ids.push(cidrTaskId);
    if (monitorTaskId) ids.push(monitorTaskId);
    if (traceTaskId) ids.push(traceTaskId);
    if (rawTcpId) ids.push(rawTcpId);
    activeTaskIdsRef.current = ids;
  }, [cidrTaskId, monitorTaskId, traceTaskId, rawTcpId]);

  useEffect(() => {
    return () => {
      cidrChannelRef.current?.close();
      monitorChannelRef.current?.close();
      traceChannelRef.current?.close();
      rawTcpChannelRef.current?.close();
      whChannelRef.current?.close();
      if (isTauriNetDiagAvailable()) {
        for (const id of activeTaskIdsRef.current) {
          void netdiagBridge.stopTask(id).catch(() => undefined);
        }
      }
    };
  }, []);

  const runQuickHost = async (host: string, port: number) => {
    setQuickBusy(true);
    try {
      const report = await netdiagBridge.quickDiagnoseHost(host, port, 2500);
      setQuickReport(report);
    } catch (err) {
      message.error(`一键诊断失败: ${String(err)}`);
    } finally {
      setQuickBusy(false);
    }
  };

  useEffect(() => {
    if (!prefill) return;
    setActiveTab("connectivity");
    setTcpHost(prefill.host);
    setTcpPort(prefill.port);
    setQuickTarget(`${prefill.host}:${prefill.port}`);
    if (prefill.autoRun && hostAvailable) {
      void runQuickHost(prefill.host, prefill.port);
    }
  }, [prefill?.nonce, hostAvailable]);

  const handleQuickDiagnose = async () => {
    const target = quickTarget.trim();
    if (!target) return;
    if (target.includes("://")) {
      setQuickBusy(true);
      try {
        setQuickReport(await netdiagBridge.quickDiagnose(target));
      } catch (err) {
        message.error(`诊断失败: ${String(err)}`);
      } finally {
        setQuickBusy(false);
      }
      return;
    }
    const idx = target.lastIndexOf(":");
    if (idx > 0) {
      const host = target.slice(0, idx).replace(/^\[|\]$/g, "");
      const port = Number(target.slice(idx + 1));
      if (host && Number.isFinite(port) && port > 0 && port <= 65535) {
        setTcpHost(host);
        setTcpPort(port);
        await runQuickHost(host, port);
        return;
      }
    }
    setQuickBusy(true);
    try {
      setQuickReport(await netdiagBridge.quickDiagnose(target));
    } catch (err) {
      message.error(`诊断失败: ${String(err)}`);
    } finally {
      setQuickBusy(false);
    }
  };

  const handleTcpPing = async () => {
    setTcpBusy(true);
    try {
      setTcpResults(await netdiagBridge.tcping(tcpHost.trim(), tcpPort, tcpCount));
    } catch (err) {
      message.error(`TCPing 失败: ${String(err)}`);
    } finally {
      setTcpBusy(false);
    }
  };

  const handlePing = async () => {
    setPingBusy(true);
    try {
      setPingResult(await netdiagBridge.ping(tcpHost.trim(), tcpCount));
    } catch (err) {
      message.error(`Ping 失败: ${String(err)}`);
    } finally {
      setPingBusy(false);
    }
  };

  const handleHostAlive = async () => {
    const target = aliveHost.trim() || tcpHost.trim();
    if (!target) return;
    setAliveBusy(true);
    try {
      setAliveReport(await netdiagBridge.hostAlive(target));
    } catch (err) {
      message.error(`无 Ping 存活探测失败: ${String(err)}`);
    } finally {
      setAliveBusy(false);
    }
  };

  const handleBatchScan = async () => {
    setBatchBusy(true);
    try {
      const targets = await netdiagBridge.parseTargets(batchInput);
      if (targets.length === 0) {
        message.warning("未解析到有效目标（支持 IP:Port、IP:80-82、IP）");
        return;
      }
      const results = await netdiagBridge.batchPortScan(targets, 32);
      setBatchResults(results);
    } catch (err) {
      message.error(`批量扫描失败: ${String(err)}`);
    } finally {
      setBatchBusy(false);
    }
  };

  const handleStartCidrScan = async () => {
    setCidrResults([]);
    setCidrNote("正在扫描...");
    cidrChannelRef.current?.close();
    const ch = new NetDiagChannel<ScanStreamEvent>((event) => {
      if (event.result) {
        setCidrResults((prev) => [...prev, event.result!]);
      }
      if (event.done) {
        setCidrTaskId(null);
        setCidrNote(
          event.error
            ? `扫描失败: ${event.error}`
            : `扫描完成，共探测 ${event.totalHosts ?? 0} 个主机`,
        );
      }
    });
    cidrChannelRef.current = ch;
    try {
      const id = await netdiagBridge.cidrScan(cidrInput.trim(), cidrPort, cidrConcurrency, ch);
      setCidrTaskId(id);
    } catch (err) {
      setCidrNote(`启动失败: ${String(err)}`);
      ch.close();
    }
  };

  const handleStopCidrScan = async () => {
    if (!cidrTaskId) return;
    await netdiagBridge.stopTask(cidrTaskId).catch(() => undefined);
    setCidrTaskId(null);
    setCidrNote("已停止扫描");
  };

  const handleStartMonitor = async () => {
    setMonitorPoints([]);
    monitorChannelRef.current?.close();
    const ch = new NetDiagChannel<TcpPingResult>((tick) => {
      setMonitorPoints((prev) => [...prev, tick].slice(-MAX_MONITOR_POINTS));
    });
    monitorChannelRef.current = ch;
    try {
      const id = await netdiagBridge.startMonitor(tcpHost.trim(), tcpPort, monitorInterval, ch);
      setMonitorTaskId(id);
    } catch (err) {
      message.error(`启动监测失败: ${String(err)}`);
      ch.close();
    }
  };

  const handleStopMonitor = async () => {
    if (!monitorTaskId) return;
    await netdiagBridge.stopTask(monitorTaskId).catch(() => undefined);
    monitorChannelRef.current?.close();
    setMonitorTaskId(null);
  };

  const handleHttpWaterfall = async () => {
    setHttpBusy(true);
    try {
      setHttpReport(await netdiagBridge.httpWaterfall(httpUrl.trim()));
    } catch (err) {
      message.error(`HTTP 耗时分析失败: ${String(err)}`);
    } finally {
      setHttpBusy(false);
    }
  };

  const handleDnsCompare = async () => {
    setDnsBusy(true);
    try {
      setDnsResults(await netdiagBridge.dnsCompare(dnsDomain.trim(), dnsType));
    } catch (err) {
      message.error(`DNS 查询失败: ${String(err)}`);
    } finally {
      setDnsBusy(false);
    }
  };

  const handleTlsInspect = async () => {
    setTlsBusy(true);
    try {
      setTlsReport(await netdiagBridge.tlsInspect(tlsTarget.trim()));
    } catch (err) {
      message.error(`TLS 探测失败: ${String(err)}`);
    } finally {
      setTlsBusy(false);
    }
  };

  const handleCorsCheck = async () => {
    setCorsBusy(true);
    try {
      const headers = corsHeaders
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      setCorsReport(
        await netdiagBridge.corsCheck(corsUrl.trim(), corsOrigin.trim(), corsMethod, headers),
      );
    } catch (err) {
      message.error(`CORS 预检失败: ${String(err)}`);
    } finally {
      setCorsBusy(false);
    }
  };

  const handleLoadIpInfo = async () => {
    setIpBusy(true);
    try {
      setIpReport(await netdiagBridge.ipInfo());
    } catch (err) {
      message.error(`IP 信息获取失败: ${String(err)}`);
    } finally {
      setIpBusy(false);
    }
  };

  const handleCalcSubnet = async () => {
    try {
      setSubnetInfo(await netdiagBridge.subnetCalc(subnetCidr.trim()));
    } catch (err) {
      message.error(`子网计算失败: ${String(err)}`);
    }
  };

  const handleLoadPorts = async () => {
    setPortsBusy(true);
    try {
      setLocalPorts(await netdiagBridge.localPorts(portFilter.trim()));
    } catch (err) {
      message.error(`读取本机端口失败: ${String(err)}`);
    } finally {
      setPortsBusy(false);
    }
  };

  const handleUdpProbe = async () => {
    setUdpBusy(true);
    try {
      setUdpResult(await netdiagBridge.udpProbe(udpTarget.trim(), udpPayload, udpHex, 2000));
    } catch (err) {
      message.error(`UDP 探测失败: ${String(err)}`);
    } finally {
      setUdpBusy(false);
    }
  };

  const handleStartTrace = async () => {
    setTraceHops([]);
    traceChannelRef.current?.close();
    const ch = new NetDiagChannel<TraceHop>((hop) => {
      setTraceHops((prev) => [...prev, hop]);
    });
    traceChannelRef.current = ch;
    try {
      const id = await netdiagBridge.traceroute(traceHost.trim(), ch);
      setTraceTaskId(id);
    } catch (err) {
      message.error(`启动 Traceroute 失败: ${String(err)}`);
      ch.close();
    }
  };

  const handleStopTrace = async () => {
    if (!traceTaskId) return;
    await netdiagBridge.stopTask(traceTaskId).catch(() => undefined);
    traceChannelRef.current?.close();
    setTraceTaskId(null);
  };

  const handleTcpConnect = async () => {
    setRawTcpLogs([]);
    rawTcpChannelRef.current?.close();
    const ch = new NetDiagChannel<TcpClientEvent>((ev) => {
      setRawTcpLogs((prev) => [...prev, ev.message].slice(-500));
    });
    rawTcpChannelRef.current = ch;
    try {
      const id = await netdiagBridge.tcpConnect(rawTcpHost.trim(), rawTcpPort, ch);
      setRawTcpId(id);
    } catch (err) {
      message.error(`TCP 连接失败: ${String(err)}`);
      ch.close();
    }
  };

  const handleTcpDisconnect = async () => {
    if (!rawTcpId) return;
    await netdiagBridge.tcpClose(rawTcpId).catch(() => undefined);
    rawTcpChannelRef.current?.close();
    setRawTcpId(null);
  };

  const handleTcpSend = async () => {
    if (!rawTcpId) return;
    try {
      await netdiagBridge.tcpSend(rawTcpId, rawTcpSend, rawTcpHex);
    } catch (err) {
      message.error(`发送失败: ${String(err)}`);
    }
  };

  const handleStartWebhook = async () => {
    whChannelRef.current?.close();
    const ch = new NetDiagChannel<WebhookRecord>((record) => {
      setWhRecords((prev) => [record, ...prev].slice(0, 500));
      setSelectedWhId((cur) => cur ?? record.id);
    });
    whChannelRef.current = ch;
    try {
      const status = await netdiagBridge.webhookStart(whPort, whStatusCode, whBody, whBind, ch);
      setWhStatus(status);
      setWhRecords([...status.records].reverse());
    } catch (err) {
      message.error(`启动 Webhook 服务失败: ${String(err)}`);
      ch.close();
    }
  };

  const handleStopWebhook = async () => {
    try {
      const status = await netdiagBridge.webhookStop();
      setWhStatus(status);
      whChannelRef.current?.close();
    } catch (err) {
      message.error(`停止 Webhook 失败: ${String(err)}`);
    }
  };

  const selectedWhRecord = useMemo(
    () => whRecords.find((r) => r.id === selectedWhId) ?? whRecords[0] ?? null,
    [whRecords, selectedWhId],
  );

  const waterfallStages = useMemo(() => {
    if (!httpReport) return [];
    const total = Math.max(httpReport.total_ms, 0.1);
    let offset = 0;
    const rows = [
      { key: "dns", label: "DNS 解析", ms: httpReport.dns_ms, color: "#315e87" },
      { key: "tcp", label: "TCP 建连", ms: httpReport.tcp_ms, color: "#d97706" },
      ...(httpReport.tls_ms !== null
        ? [{ key: "tls", label: "TLS 握手", ms: httpReport.tls_ms, color: "#6d5cae" }]
        : []),
      { key: "ttfb", label: "TTFB 首字节", ms: httpReport.ttfb_ms, color: "#00b42a" },
      { key: "transfer", label: "响应下载", ms: httpReport.transfer_ms, color: "#0891b2" },
    ];
    return rows.map((row) => {
      const leftPct = (offset / total) * 100;
      const widthPct = Math.max((row.ms / total) * 100, 1.2);
      offset += row.ms;
      return { ...row, leftPct, widthPct };
    });
  }, [httpReport]);

  return (
    <div className="netdiag-workspace">
      {!hostAvailable && (
        <Alert
          type="warning"
          showIcon
          message="当前运行环境未检测到 Tauri 原生宿主"
          description="网络诊断引擎由 Rust `crates/netdiag` 提供，请在桌面应用窗口中使用。"
        />
      )}

      <div className="netdiag-tabs">
        <Tabs
          activeKey={activeTab}
          onChange={setActiveTab}
          items={[
            {
              key: "http_debugger",
              label: (
                <Space size={6}>
                  <Send size={14} />
                  接口调试
                </Space>
              ),
              children: <HttpDebuggerPane />,
            },
            {
              key: "connectivity",
              label: (
                <Space size={6}>
                  <Activity size={14} />
                  连通性与监测
                </Space>
              ),
              children: (
                <Space direction="vertical" size={12} style={{ width: "100%" }}>
                  <Card size="small" title="一键快速诊断（数据库 host:port / URL）" className="netdiag-card">
                    <div className="netdiag-row">
                      <Input
                        value={quickTarget}
                        onChange={(e) => setQuickTarget(e.target.value)}
                        placeholder="如 127.0.0.1:5432 或 https://example.com"
                        style={{ width: 320 }}
                        onPressEnter={() => void handleQuickDiagnose()}
                      />
                      <Button
                        type="primary"
                        icon={<Radar size={14} />}
                        loading={quickBusy}
                        disabled={!hostAvailable}
                        onClick={() => void handleQuickDiagnose()}
                      >
                        开始诊断
                      </Button>
                    </div>
                    {quickReport && (
                      <Alert
                        style={{ marginTop: 10 }}
                        type={quickReport.tcp_check.reachable ? "success" : "error"}
                        showIcon
                        message={`${quickReport.target_host}:${quickReport.target_port} — ${
                          quickReport.tcp_check.reachable ? "可达" : "不可达"
                        }`}
                        description={quickReport.summary}
                      />
                    )}
                  </Card>

                  <Card size="small" title="无 Ping 存活探测（禁 ping / 禁 telnet 内网专用）" className="netdiag-card">
                    <div className="netdiag-row">
                      <Input
                        value={aliveHost}
                        onChange={(e) => setAliveHost(e.target.value)}
                        placeholder="输入目标 IP 或域名（不走 ICMP / telnet）"
                        style={{ width: 280 }}
                        onPressEnter={() => void handleHostAlive()}
                      />
                      <Button
                        type="primary"
                        loading={aliveBusy}
                        disabled={!hostAvailable}
                        onClick={() => void handleHostAlive()}
                      >
                        无 Ping 探测
                      </Button>
                      <Text type="secondary">
                        并发探测 16 个常见端口：开放或收到 TCP RST 均证明主机在线，同网段自动查询 ARP MAC。
                      </Text>
                    </div>
                    {aliveReport && (
                      <div style={{ marginTop: 10 }}>
                        <Alert
                          type={aliveReport.alive ? "success" : "warning"}
                          showIcon
                          message={`${aliveReport.host}${aliveReport.resolved_ip ? ` (${aliveReport.resolved_ip})` : ""} — ${
                            aliveReport.alive ? "在线" : "未检测到存活信号"
                          }`}
                          description={aliveReport.summary}
                        />
                        <div style={{ marginTop: 8, display: "flex", flexWrap: "wrap", gap: 6 }}>
                          {aliveReport.arp_mac && <Tag color="blue">ARP MAC: {aliveReport.arp_mac}</Tag>}
                          {aliveReport.items.map((item) => (
                            <Tag
                              key={item.port}
                              color={
                                item.state === "open"
                                  ? "green"
                                  : item.state === "refused"
                                    ? "orange"
                                    : "default"
                              }
                            >
                              :{item.port}{" "}
                              {item.state === "open"
                                ? "开放"
                                : item.state === "refused"
                                  ? "RST(在线)"
                                  : item.state === "timeout"
                                    ? "超时"
                                    : "异常"}
                            </Tag>
                          ))}
                        </div>
                      </div>
                    )}
                  </Card>

                  <div className="netdiag-grid-2">
                    <Card size="small" title="TCPing / ICMP Ping" className="netdiag-card">
                      <div className="netdiag-row">
                        <Input
                          value={tcpHost}
                          onChange={(e) => setTcpHost(e.target.value)}
                          placeholder="主机 / IP"
                          style={{ width: 170 }}
                        />
                        <InputNumber min={1} max={65535} value={tcpPort} onChange={(v) => setTcpPort(v ?? 80)} style={{ width: 90 }} />
                        <InputNumber min={1} max={50} value={tcpCount} onChange={(v) => setTcpCount(v ?? 4)} style={{ width: 70 }} />
                        <Button type="primary" loading={tcpBusy} disabled={!hostAvailable} onClick={() => void handleTcpPing()}>
                          TCPing
                        </Button>
                        <Button loading={pingBusy} disabled={!hostAvailable} onClick={() => void handlePing()}>
                          Ping
                        </Button>
                      </div>
                      {pingResult && (
                        <div style={{ marginTop: 8 }}>
                          <Tag color={pingResult.received > 0 ? "green" : "red"}>
                            {pingResult.method} · 收 {pingResult.received}/{pingResult.sent} · 丢包 {pingResult.loss_percent.toFixed(1)}%
                          </Tag>
                          {pingResult.avg_ms !== null && (
                            <Text type="secondary">
                              min {pingResult.min_ms?.toFixed(1)}ms / avg {pingResult.avg_ms.toFixed(1)}ms / max {pingResult.max_ms?.toFixed(1)}ms
                            </Text>
                          )}
                        </div>
                      )}
                      <Table
                        style={{ marginTop: 8 }}
                        size="small"
                        pagination={false}
                        rowKey={(_, idx) => String(idx)}
                        dataSource={tcpResults}
                        columns={[
                          { title: "目标", render: (_, r) => `${r.host}:${r.port}` },
                          {
                            title: "状态",
                            render: (_, r) => (
                              <Tag color={r.reachable ? "green" : "red"}>{r.reachable ? "可达" : "失败"}</Tag>
                            ),
                          },
                          {
                            title: "耗时 / 错误",
                            render: (_, r) => (r.latency_ms !== null ? `${r.latency_ms.toFixed(2)} ms` : r.error ?? "-"),
                          },
                        ]}
                      />
                    </Card>

                    <Card
                      size="small"
                      title="持续 TCPing 监测（最近 300 点）"
                      className="netdiag-card"
                      extra={
                        <Space size={6}>
                          <InputNumber
                            min={200}
                            max={60000}
                            step={200}
                            value={monitorInterval}
                            onChange={(v) => setMonitorInterval(v ?? 1000)}
                            addonAfter="ms"
                            style={{ width: 120 }}
                          />
                          {monitorTaskId ? (
                            <Button danger size="small" icon={<Square size={12} />} onClick={() => void handleStopMonitor()}>
                              停止
                            </Button>
                          ) : (
                            <Button type="primary" size="small" icon={<Play size={12} />} disabled={!hostAvailable} onClick={() => void handleStartMonitor()}>
                              开始监测
                            </Button>
                          )}
                        </Space>
                      }
                    >
                      <LatencySvgChart points={monitorPoints} />
                      <Text type="secondary" style={{ fontSize: 12 }}>
                        已采集 {monitorPoints.length} 个采样点
                        {monitorPoints.length > 0 &&
                          ` · 最新: ${
                            monitorPoints[monitorPoints.length - 1].reachable
                              ? `${monitorPoints[monitorPoints.length - 1].latency_ms?.toFixed(2)} ms`
                              : "超时/不可达"
                          }`}
                      </Text>
                    </Card>
                  </div>

                  <div className="netdiag-grid-2">
                    <Card size="small" title="批量端口扫描（默认含常用数据库端口）" className="netdiag-card">
                      <Input.TextArea
                        rows={2}
                        value={batchInput}
                        onChange={(e) => setBatchInput(e.target.value)}
                        placeholder="支持 IP:Port、IP:80-82,443 或仅填 IP"
                      />
                      <Button style={{ marginTop: 8 }} loading={batchBusy} disabled={!hostAvailable} onClick={() => void handleBatchScan()}>
                        执行扫描
                      </Button>
                      <Table
                        style={{ marginTop: 8 }}
                        size="small"
                        pagination={{ pageSize: 8 }}
                        rowKey={(r, i) => `${r.host}:${r.port}:${i}`}
                        dataSource={batchResults}
                        columns={[
                          { title: "目标", render: (_, r) => `${r.host}:${r.port}` },
                          {
                            title: "状态",
                            render: (_, r) => (
                              <Tag color={r.reachable ? "green" : "default"}>{r.reachable ? "开放" : "关闭"}</Tag>
                            ),
                          },
                          {
                            title: "耗时",
                            render: (_, r) => (r.latency_ms !== null ? `${r.latency_ms.toFixed(1)} ms` : r.error ?? "-"),
                          },
                        ]}
                      />
                    </Card>

                    <Card size="small" title="CIDR 网段端口扫描（上限 4,096 主机 / 128 并发）" className="netdiag-card">
                      <div className="netdiag-row">
                        <Input value={cidrInput} onChange={(e) => setCidrInput(e.target.value)} style={{ width: 160 }} placeholder="192.168.1.0/24" />
                        <InputNumber min={1} max={65535} value={cidrPort} onChange={(v) => setCidrPort(v ?? 5432)} style={{ width: 90 }} />
                        <InputNumber min={1} max={128} value={cidrConcurrency} onChange={(v) => setCidrConcurrency(v ?? 32)} style={{ width: 80 }} />
                        {cidrTaskId ? (
                          <Button danger icon={<Square size={12} />} onClick={() => void handleStopCidrScan()}>
                            停止
                          </Button>
                        ) : (
                          <Button type="primary" disabled={!hostAvailable} onClick={() => void handleStartCidrScan()}>
                            扫描网段
                          </Button>
                        )}
                      </div>
                      {cidrNote && <Text type="secondary" style={{ display: "block", marginTop: 6 }}>{cidrNote}</Text>}
                      <Table
                        style={{ marginTop: 8 }}
                        size="small"
                        pagination={{ pageSize: 8 }}
                        rowKey={(r, i) => `${r.host}:${r.port}:${i}`}
                        dataSource={cidrResults}
                        columns={[
                          { title: "存活主机", render: (_, r) => `${r.host}:${r.port}` },
                          { title: "延迟", render: (_, r) => `${(r.latency_ms ?? 0).toFixed(1)} ms` },
                        ]}
                      />
                    </Card>
                  </div>
                </Space>
              ),
            },
            {
              key: "waterfall",
              label: (
                <Space size={6}>
                  <Globe size={14} />
                  HTTP 链路耗时
                </Space>
              ),
              children: (
                <Card size="small" title="五阶段瀑布图（DNS / TCP / TLS / TTFB / Transfer）" className="netdiag-card">
                  <div className="netdiag-row">
                    <Input
                      value={httpUrl}
                      onChange={(e) => setHttpUrl(e.target.value)}
                      placeholder="https://example.com"
                      style={{ width: 420 }}
                      onPressEnter={() => void handleHttpWaterfall()}
                    />
                    <Button type="primary" loading={httpBusy} disabled={!hostAvailable} onClick={() => void handleHttpWaterfall()}>
                      分析耗时
                    </Button>
                  </div>
                  {httpReport && (
                    <div style={{ marginTop: 16 }}>
                      <Space style={{ marginBottom: 12 }}>
                        <Tag color="blue">HTTP {httpReport.status_code}</Tag>
                        <Tag>IP {httpReport.resolved_ip}</Tag>
                        <Tag color="green">总耗时 {httpReport.total_ms.toFixed(2)} ms</Tag>
                      </Space>
                      {waterfallStages.map((stage) => (
                        <div className="netdiag-waterfall-row" key={stage.key}>
                          <Text>{stage.label}</Text>
                          <div className="netdiag-waterfall-track">
                            <div
                              className="netdiag-waterfall-bar"
                              style={{
                                left: `${Math.min(stage.leftPct, 98)}%`,
                                width: `${Math.min(stage.widthPct, 100 - Math.min(stage.leftPct, 98))}%`,
                                background: stage.color,
                              }}
                            />
                          </div>
                          <Text className="netdiag-mono" style={{ textAlign: "right" }}>
                            {stage.ms.toFixed(2)} ms
                          </Text>
                        </div>
                      ))}
                    </div>
                  )}
                </Card>
              ),
            },
            {
              key: "dns_tls_cors",
              label: (
                <Space size={6}>
                  <ShieldCheck size={14} />
                  DNS / TLS / CORS
                </Space>
              ),
              children: (
                <Space direction="vertical" size={12} style={{ width: "100%" }}>
                  <Card size="small" title="DNS 多服务器对比（系统 / 阿里 / Cloudflare / Google）" className="netdiag-card">
                    <div className="netdiag-row">
                      <Input value={dnsDomain} onChange={(e) => setDnsDomain(e.target.value)} style={{ width: 240 }} placeholder="域名" />
                      <Select
                        value={dnsType}
                        onChange={setDnsType}
                        style={{ width: 100 }}
                        options={["A", "AAAA", "CNAME", "MX", "TXT", "NS", "SOA"].map((v) => ({ value: v, label: v }))}
                      />
                      <Button type="primary" loading={dnsBusy} disabled={!hostAvailable} onClick={() => void handleDnsCompare()}>
                        并行对比
                      </Button>
                    </div>
                    <Table
                      style={{ marginTop: 8 }}
                      size="small"
                      pagination={false}
                      rowKey={(r) => `${r.server}-${r.record_type}`}
                      dataSource={dnsResults}
                      columns={[
                        { title: "DNS 服务器", dataIndex: "server", width: 140 },
                        { title: "耗时", render: (_, r) => `${r.latency_ms.toFixed(1)} ms`, width: 100 },
                        {
                          title: "解析结果 / 错误",
                          render: (_, r) =>
                            r.error ? <Tag color="red">{r.error}</Tag> : r.values.join(", ") || "-",
                        },
                      ]}
                    />
                  </Card>

                  <div className="netdiag-grid-2">
                    <Card size="small" title="TLS 证书检查" className="netdiag-card">
                      <div className="netdiag-row">
                        <Input value={tlsTarget} onChange={(e) => setTlsTarget(e.target.value)} style={{ width: 240 }} placeholder="example.com:443" />
                        <Button type="primary" loading={tlsBusy} disabled={!hostAvailable} onClick={() => void handleTlsInspect()}>
                          检查证书
                        </Button>
                      </div>
                      {tlsReport && (
                        <Descriptions size="small" column={1} bordered style={{ marginTop: 10 }}>
                          <Descriptions.Item label="协议 / ALPN">
                            {tlsReport.negotiated_protocol} {tlsReport.alpn ? `(${tlsReport.alpn})` : ""}
                          </Descriptions.Item>
                          <Descriptions.Item label="剩余有效期">
                            <Tag color={tlsReport.days_remaining < 0 ? "red" : tlsReport.days_remaining < 30 ? "orange" : "green"}>
                              {tlsReport.days_remaining} 天
                            </Tag>
                          </Descriptions.Item>
                          <Descriptions.Item label="颁发者">{tlsReport.issuer}</Descriptions.Item>
                          <Descriptions.Item label="主题">{tlsReport.subject}</Descriptions.Item>
                          <Descriptions.Item label="有效期">{tlsReport.valid_from} ~ {tlsReport.valid_until}</Descriptions.Item>
                          <Descriptions.Item label="SAN">{tlsReport.san_domains.join(", ") || "-"}</Descriptions.Item>
                        </Descriptions>
                      )}
                    </Card>

                    <Card size="small" title="CORS 预检诊断" className="netdiag-card">
                      <Space direction="vertical" size={8} style={{ width: "100%" }}>
                        <Input value={corsUrl} onChange={(e) => setCorsUrl(e.target.value)} addonBefore="URL" />
                        <Input value={corsOrigin} onChange={(e) => setCorsOrigin(e.target.value)} addonBefore="Origin" />
                        <div className="netdiag-row">
                          <Select
                            value={corsMethod}
                            onChange={setCorsMethod}
                            style={{ width: 110 }}
                            options={["GET", "POST", "PUT", "DELETE", "PATCH"].map((v) => ({ value: v, label: v }))}
                          />
                          <Input value={corsHeaders} onChange={(e) => setCorsHeaders(e.target.value)} style={{ flex: 1 }} placeholder="自定义 Headers，逗号分隔" />
                          <Button type="primary" loading={corsBusy} disabled={!hostAvailable} onClick={() => void handleCorsCheck()}>
                            预检
                          </Button>
                        </div>
                        {corsReport && (
                          <Alert
                            type={corsReport.allowed ? "success" : "error"}
                            showIcon
                            message={corsReport.allowed ? "CORS 预检通过" : "CORS 预检存在问题"}
                            description={
                              corsReport.issues.length > 0 ? (
                                <ul style={{ margin: 0, paddingLeft: 18 }}>
                                  {corsReport.issues.map((issue, idx) => <li key={idx}>{issue}</li>)}
                                </ul>
                              ) : (
                                `Allow-Origin: ${corsReport.allow_origin ?? "-"}`
                              )
                            }
                          />
                        )}
                      </Space>
                    </Card>
                  </div>
                </Space>
              ),
            },
            {
              key: "ip_subnet_ports",
              label: (
                <Space size={6}>
                  <Network size={14} />
                  IP / 子网 / 端口
                </Space>
              ),
              children: (
                <Space direction="vertical" size={12} style={{ width: "100%" }}>
                  <div className="netdiag-grid-2">
                    <Card
                      size="small"
                      title="本机网卡与公网 IP"
                      className="netdiag-card"
                      extra={
                        <Button size="small" icon={<RefreshCw size={12} />} loading={ipBusy} disabled={!hostAvailable} onClick={() => void handleLoadIpInfo()}>
                          刷新
                        </Button>
                      }
                    >
                      {ipReport ? (
                        <>
                          <div style={{ marginBottom: 8 }}>
                            <Text strong>公网 IP：</Text>
                            {ipReport.public_ip ? (
                              <Tag color="blue">{ipReport.public_ip}</Tag>
                            ) : (
                              <Text type="secondary">{ipReport.public_ip_error ?? "未获取"}</Text>
                            )}
                          </div>
                          <Table
                            size="small"
                            pagination={false}
                            rowKey="name"
                            dataSource={ipReport.local_interfaces}
                            columns={[
                              { title: "网卡", dataIndex: "name", width: 160 },
                              { title: "地址", render: (_, r) => r.addresses.join(", ") },
                            ]}
                          />
                        </>
                      ) : (
                        <Text type="secondary">点击右上角“刷新”获取本机网卡与公网出口 IP。</Text>
                      )}
                    </Card>

                    <Card size="small" title="CIDR 子网计算器" className="netdiag-card">
                      <div className="netdiag-row">
                        <Input value={subnetCidr} onChange={(e) => setSubnetCidr(e.target.value)} style={{ width: 220 }} placeholder="192.168.1.0/24" />
                        <Button type="primary" disabled={!hostAvailable} onClick={() => void handleCalcSubnet()}>
                          计算
                        </Button>
                      </div>
                      {subnetInfo && (
                        <Descriptions size="small" column={2} bordered style={{ marginTop: 10 }}>
                          <Descriptions.Item label="网络地址">{subnetInfo.network}</Descriptions.Item>
                          <Descriptions.Item label="子网掩码">{subnetInfo.netmask}</Descriptions.Item>
                          <Descriptions.Item label="广播地址">{subnetInfo.broadcast}</Descriptions.Item>
                          <Descriptions.Item label="总地址 / 可用">{subnetInfo.total_hosts} / {subnetInfo.usable_hosts}</Descriptions.Item>
                          <Descriptions.Item label="首可用">{subnetInfo.first_usable}</Descriptions.Item>
                          <Descriptions.Item label="末可用">{subnetInfo.last_usable}</Descriptions.Item>
                        </Descriptions>
                      )}
                    </Card>
                  </div>

                  <Card size="small" title="本机监听端口" className="netdiag-card">
                    <div className="netdiag-row" style={{ marginBottom: 8 }}>
                      <Input
                        value={portFilter}
                        onChange={(e) => setPortFilter(e.target.value)}
                        placeholder="按端口 / 进程名 / 协议过滤"
                        style={{ width: 260 }}
                        onPressEnter={() => void handleLoadPorts()}
                      />
                      <Button type="primary" loading={portsBusy} disabled={!hostAvailable} onClick={() => void handleLoadPorts()}>
                        查询端口
                      </Button>
                    </div>
                    <Table
                      size="small"
                      pagination={{ pageSize: 12 }}
                      rowKey={(r, i) => `${r.protocol}:${r.address}:${r.port}:${i}`}
                      dataSource={localPorts}
                      columns={[
                        { title: "协议", dataIndex: "protocol", width: 70 },
                        { title: "监听地址", dataIndex: "address", width: 160 },
                        { title: "端口", dataIndex: "port", width: 90 },
                        { title: "状态", dataIndex: "state", width: 120 },
                        { title: "PID", dataIndex: "pid", width: 80 },
                        { title: "进程", dataIndex: "process" },
                      ]}
                    />
                  </Card>
                </Space>
              ),
            },
            {
              key: "socket_trace",
              label: (
                <Space size={6}>
                  <Network size={14} />
                  UDP / Trace / TCP
                </Space>
              ),
              children: (
                <Space direction="vertical" size={12} style={{ width: "100%" }}>
                  <div className="netdiag-grid-2">
                    <Card size="small" title="UDP 探测" className="netdiag-card">
                      <Space direction="vertical" size={8} style={{ width: "100%" }}>
                        <Input value={udpTarget} onChange={(e) => setUdpTarget(e.target.value)} addonBefore="目标" placeholder="127.0.0.1:53" />
                        <div className="netdiag-row">
                          <Input value={udpPayload} onChange={(e) => setUdpPayload(e.target.value)} style={{ flex: 1 }} placeholder="发送内容" />
                          <Checkbox checked={udpHex} onChange={(e) => setUdpHex(e.target.checked)}>Hex</Checkbox>
                          <Button type="primary" loading={udpBusy} disabled={!hostAvailable} onClick={() => void handleUdpProbe()}>
                            发送
                          </Button>
                        </div>
                        {udpResult && (
                          <div className="netdiag-console">
                            <div>目标: {udpResult.target} | 已发送 {udpResult.sent_bytes} bytes</div>
                            {udpResult.error ? (
                              <div style={{ color: "#f87171" }}>错误: {udpResult.error}</div>
                            ) : (
                              <>
                                <div>耗时: {udpResult.latency_ms?.toFixed(2)} ms</div>
                                <div>文本: {udpResult.reply}</div>
                                <div>Hex: {udpResult.reply_hex}</div>
                              </>
                            )}
                          </div>
                        )}
                      </Space>
                    </Card>

                    <Card size="small" title="Traceroute 路由追踪" className="netdiag-card">
                      <div className="netdiag-row">
                        <Input value={traceHost} onChange={(e) => setTraceHost(e.target.value)} style={{ width: 220 }} placeholder="主机或 IP" />
                        {traceTaskId ? (
                          <Button danger icon={<Square size={12} />} onClick={() => void handleStopTrace()}>
                            停止
                          </Button>
                        ) : (
                          <Button type="primary" disabled={!hostAvailable} onClick={() => void handleStartTrace()}>
                            开始追踪
                          </Button>
                        )}
                      </div>
                      <div className="netdiag-console" style={{ marginTop: 8 }}>
                        {traceHops.length === 0
                          ? "等待跳点输出..."
                          : traceHops.map((h, i) => (
                              <div className="netdiag-console-line" key={i}>
                                #{h.hop} {h.ip || "*"} {h.latency_ms !== null ? `(${h.latency_ms.toFixed(1)} ms)` : ""} — {h.raw}
                              </div>
                            ))}
                      </div>
                    </Card>
                  </div>

                  <Card size="small" title="原始 TCP 交互客户端" className="netdiag-card">
                    <div className="netdiag-row" style={{ marginBottom: 8 }}>
                      <Input value={rawTcpHost} onChange={(e) => setRawTcpHost(e.target.value)} style={{ width: 180 }} placeholder="主机" />
                      <InputNumber min={1} max={65535} value={rawTcpPort} onChange={(v) => setRawTcpPort(v ?? 80)} style={{ width: 90 }} />
                      {rawTcpId ? (
                        <Button danger onClick={() => void handleTcpDisconnect()}>断开</Button>
                      ) : (
                        <Button type="primary" disabled={!hostAvailable} onClick={() => void handleTcpConnect()}>连接</Button>
                      )}
                      <Input value={rawTcpSend} onChange={(e) => setRawTcpSend(e.target.value)} style={{ flex: 1, minWidth: 180 }} placeholder="发送消息" />
                      <Checkbox checked={rawTcpHex} onChange={(e) => setRawTcpHex(e.target.checked)}>Hex</Checkbox>
                      <Button disabled={!rawTcpId} onClick={() => void handleTcpSend()}>发送</Button>
                    </div>
                    <div className="netdiag-console">
                      {rawTcpLogs.length === 0
                        ? "未连接或暂无收发消息"
                        : rawTcpLogs.map((msg, i) => (
                            <div className="netdiag-console-line" key={i}>
                              [{msg.direction.toUpperCase()}] {msg.payload} ({msg.hex})
                            </div>
                          ))}
                    </div>
                  </Card>
                </Space>
              ),
            },
            {
              key: "webhook",
              label: (
                <Space size={6}>
                  <Webhook size={14} />
                  Webhook Echo
                </Space>
              ),
              children: (
                <Card size="small" title="本地 Webhook Echo Server" className="netdiag-card">
                  <div className="netdiag-row" style={{ marginBottom: 10 }}>
                    <Select
                      value={whBind}
                      onChange={setWhBind}
                      style={{ width: 130 }}
                      options={[
                        { value: "127.0.0.1", label: "127.0.0.1" },
                        { value: "0.0.0.0", label: "0.0.0.0" },
                      ]}
                    />
                    <InputNumber min={1} max={65535} value={whPort} onChange={(v) => setWhPort(v ?? 9090)} addonBefore="端口" style={{ width: 140 }} />
                    <InputNumber min={100} max={599} value={whStatusCode} onChange={(v) => setWhStatusCode(v ?? 200)} addonBefore="状态码" style={{ width: 140 }} />
                    <Input value={whBody} onChange={(e) => setWhBody(e.target.value)} style={{ flex: 1, minWidth: 180 }} addonBefore="响应体" />
                    {whStatus?.running ? (
                      <Button danger icon={<Square size={12} />} onClick={() => void handleStopWebhook()}>
                        停止
                      </Button>
                    ) : (
                      <Button type="primary" icon={<Play size={12} />} disabled={!hostAvailable} onClick={() => void handleStartWebhook()}>
                        启动
                      </Button>
                    )}
                    <Button
                      icon={<Trash2 size={12} />}
                      onClick={() => {
                        setWhRecords([]);
                        setSelectedWhId(null);
                        void netdiagBridge.webhookClear().catch(() => undefined);
                      }}
                    >
                      清空
                    </Button>
                  </div>
                  {whBind === "0.0.0.0" && (
                    <Alert
                      style={{ marginBottom: 10 }}
                      type="warning"
                      showIcon
                      message="当前选择绑定 0.0.0.0，局域网内其他主机均可访问此回调端口。"
                    />
                  )}
                  <div className="netdiag-webhook-split">
                    <div className="netdiag-webhook-list">
                      {whRecords.length === 0 ? (
                        <div style={{ padding: 16 }}><Text type="secondary">暂无回调请求</Text></div>
                      ) : (
                        whRecords.map((rec) => (
                          <div
                            key={rec.id}
                            className={`netdiag-webhook-item ${selectedWhRecord?.id === rec.id ? "active" : ""}`}
                            onClick={() => setSelectedWhId(rec.id)}
                          >
                            <Tag color="blue">{rec.method}</Tag>
                            <Text className="netdiag-mono">{rec.path}{rec.query ? `?${rec.query}` : ""}</Text>
                            <div><Text type="secondary" style={{ fontSize: 11 }}>{rec.remote_addr}</Text></div>
                          </div>
                        ))
                      )}
                    </div>
                    <div className="netdiag-console" style={{ maxHeight: 360 }}>
                      {selectedWhRecord ? (
                        <>
                          <div><strong>{selectedWhRecord.method}</strong> {selectedWhRecord.path}{selectedWhRecord.query ? `?${selectedWhRecord.query}` : ""}</div>
                          <div style={{ color: "#94a3b8", marginBottom: 8 }}>来源: {selectedWhRecord.remote_addr}</div>
                          <div>--- Headers ---</div>
                          {selectedWhRecord.headers.map(([k, v], i) => (
                            <div key={i}>{k}: {v}</div>
                          ))}
                          <div style={{ marginTop: 8 }}>--- Body ---</div>
                          <div>{selectedWhRecord.body || "<empty>"}</div>
                        </>
                      ) : (
                        "选择左侧一条回调请求以查看详情"
                      )}
                    </div>
                  </div>
                </Card>
              ),
            },
          ]}
        />
      </div>
    </div>
  );
}

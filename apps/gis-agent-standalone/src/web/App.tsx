import { lazy, Suspense, useEffect, useMemo, useState } from "react";
import { Button, ConfigProvider, Input, InputNumber, Modal, Space, Switch, Tag, message } from "antd";
import zhCN from "antd/locale/zh_CN";
import { Database, Play, Plus, Settings2, Trash2 } from "lucide-react";
import {
  GisAgentPanel,
  createHttpSseGisAgentTransport,
  type GisAgentRuntimeInfo,
} from "@db-studio/gis-agent-ui";

const RustTasks = lazy(() => import("./RustTasks"));

interface RustJob {
  runId: string;
  revision: number;
  status: string;
  requested: string | null;
}

const jobStates: Record<string, string> = {
  paused: "已暂停", running: "执行中", waiting_approval: "待审批", completed: "已完成",
  failed: "失败", aborted: "已取消", interrupted: "执行中断，请核对输出",
};

interface PublicStandaloneConnection {
  id: string;
  name: string;
  engine: "postgres";
  host: string;
  port: number;
  database: string;
  user: string;
  ssl: boolean;
  passwordSet: boolean;
  endpoint: string;
}

interface PublicStandaloneConfig {
  baseURL: string;
  model: string;
  apiKeySet: boolean;
  temperature: number;
  maxOutputTokens: number;
  timeoutMs: number;
}

export default function App() {
  const transport = useMemo(() => createHttpSseGisAgentTransport(), []);
  const [runtime, setRuntime] = useState<(GisAgentRuntimeInfo & { rustJobsEnabled?: boolean; rustExecution?: boolean }) | null>(null);
  const [jobsOpen, setJobsOpen] = useState(false);
  const [jobs, setJobs] = useState<RustJob[]>([]);
  const [loadingJobs, setLoadingJobs] = useState(false);
  const [jobsError, setJobsError] = useState(false);
  const loadJobs = async () => {
    setLoadingJobs(true);
    setJobsError(false);
    try {
      const response = await fetch("/api/rust/jobs", { cache: "no-store", headers: { "X-Harness-Jobs": "local" } });
      if (!response.ok) throw new Error();
      setJobs((await response.json()).jobs);
    } catch {
      setJobsError(true);
    } finally {
      setLoadingJobs(false);
    }
  };
  const [config, setConfig] = useState<PublicStandaloneConfig | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [dbManagerOpen, setDbManagerOpen] = useState(false);
  const [connections, setConnections] = useState<PublicStandaloneConnection[]>([]);
  const [savingConn, setSavingConn] = useState(false);
  const [testingConnId, setTestingConnId] = useState<string | null>(null);
  const [connName, setConnName] = useState("");
  const [connHost, setConnHost] = useState("127.0.0.1");
  const [connPort, setConnPort] = useState(5432);
  const [connDatabase, setConnDatabase] = useState("postgres");
  const [connUser, setConnUser] = useState("postgres");
  const [connPassword, setConnPassword] = useState("");
  const [connSsl, setConnSsl] = useState(false);

  const [baseURL, setBaseURL] = useState("https://dashscope.aliyuncs.com/compatible-mode/v1");
  const [model, setModel] = useState("qwen3.6-flash");
  const [apiKey, setApiKey] = useState("");
  const [temperature, setTemperature] = useState(0.2);
  const [maxOutputTokens, setMaxOutputTokens] = useState(2048);
  const [timeoutMs, setTimeoutMs] = useState(60_000);

  const loadConfig = async () => {
    try {
      const response = await fetch("/api/config");
      if (!response.ok) return;
      const data = (await response.json()) as PublicStandaloneConfig;
      setConfig(data);
      setBaseURL(data.baseURL);
      setModel(data.model);
      setTemperature(data.temperature);
      setMaxOutputTokens(data.maxOutputTokens);
      setTimeoutMs(data.timeoutMs);
      setApiKey("");
    } catch {
      // Server may still be starting up.
    }
  };

  const loadConnections = async () => {
    try {
      const response = await fetch("/api/connections");
      if (!response.ok) return;
      const list = (await response.json()) as PublicStandaloneConnection[];
      setConnections(Array.isArray(list) ? list : []);
    } catch {
      // ignore
    }
  };

  useEffect(() => {
    void transport.runtime().then(info => {
      setRuntime(info);
      if ("rustExecution" in info && info.rustExecution && location.hash === "#rust") {
        setJobsOpen(true);
        void loadJobs();
      }
    }).catch(() => undefined);
    void loadConfig();
    void loadConnections();
  }, [transport]);

  const handleAddConnection = async () => {
    if (!connName.trim() || !connHost.trim() || !connDatabase.trim() || !connUser.trim()) {
      message.warning("请填写连接名称、主机、数据库和用户名。");
      return;
    }
    setSavingConn(true);
    try {
      const response = await fetch("/api/connections", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: connName.trim(),
          host: connHost.trim(),
          port: connPort,
          database: connDatabase.trim(),
          user: connUser.trim(),
          password: connPassword,
          ssl: connSsl,
        }),
      });
      if (!response.ok) {
        const text = await response.text();
        throw new Error(text || `HTTP ${response.status}`);
      }
      setConnName("");
      setConnPassword("");
      await loadConnections();
      message.success("已保存 PostGIS 连接");
    } catch (error) {
      message.error(error instanceof Error ? error.message : "保存连接失败");
    } finally {
      setSavingConn(false);
    }
  };

  const handleTestConnection = async (id: string) => {
    setTestingConnId(id);
    try {
      const response = await fetch(`/api/connections/${encodeURIComponent(id)}/test`, { method: "POST" });
      const data = await response.json() as { ok?: boolean; database?: string; serverVersion?: string; error?: string };
      if (!response.ok) throw new Error(data.error || `HTTP ${response.status}`);
      message.success(`连接成功：${data.database ?? ""} (${data.serverVersion ?? "PostgreSQL"})`);
    } catch (error) {
      message.error(error instanceof Error ? error.message : "连接测试失败");
    } finally {
      setTestingConnId(null);
    }
  };

  const handleDeleteConnection = async (id: string) => {
    try {
      await fetch(`/api/connections/${encodeURIComponent(id)}`, { method: "DELETE" });
      await loadConnections();
      message.info("已删除连接");
    } catch (error) {
      message.error(error instanceof Error ? error.message : "删除连接失败");
    }
  };

  const handleSaveConfig = async () => {
    setSaving(true);
    try {
      const response = await fetch("/api/config", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          baseURL: baseURL.trim(),
          model: model.trim(),
          ...(apiKey.trim() ? { apiKey: apiKey.trim() } : {}),
          temperature,
          maxOutputTokens,
          timeoutMs,
        }),
      });
      if (!response.ok) {
        const text = await response.text();
        throw new Error(text || `HTTP ${response.status}`);
      }
      const saved = (await response.json()) as PublicStandaloneConfig;
      setConfig(saved);
      setApiKey("");
      setSettingsOpen(false);
      if (!saved.apiKeySet && config?.apiKeySet) {
        message.warning("模型地址已改变，请为新地址配置 API Key。");
      } else {
        message.success("已保存模型配置");
      }
    } catch (error) {
      message.error(error instanceof Error ? error.message : "保存模型配置失败");
    } finally {
      setSaving(false);
    }
  };

  return (
    <ConfigProvider locale={zhCN}>
      <div className="standalone-shell">
        <header className="standalone-topbar">
          <div className="standalone-brand">
            <span className="standalone-brand-icon" style={{ background: "transparent", padding: 0 }}>
              <img src="./logo.svg" alt="DB Studio GIS AI" width={28} height={28} style={{ display: "block", borderRadius: 7 }} />
            </span>
            <div className="standalone-brand-text">
              <b>Spatial Harness</b>
              <span>独立空间分析工作台</span>
            </div>
          </div>

          <Space size={8}>
            {runtime?.rustJobsEnabled && (
              <Button size="small" onClick={() => { setJobsOpen(true); void loadJobs(); }}>Rust 任务</Button>
            )}
            {runtime ? (
              runtime.available ? (
                <Tag color={runtime.spatialAnalysisMode === "full" ? "green" : "gold"}>
                  GDAL {runtime.version ?? "可用"}
                  {runtime.spatialAnalysisMode === "full" ? " · 完整空间分析" : " · 基础模式"}
                </Tag>
              ) : (
                <Tag color="red">GDAL 不可用</Tag>
              )
            ) : null}
            {config ? (
              <Tag color={config.apiKeySet ? "blue" : "orange"}>
                {config.apiKeySet ? `模型：${config.model}` : "未配置 API Key"}
              </Tag>
            ) : null}
            <Button
              size="small"
              icon={<Database size={13} />}
              onClick={() => {
                void loadConnections();
                setDbManagerOpen(true);
              }}
            >
              数据库管理{connections.length > 0 ? ` (${connections.length})` : ""}
            </Button>
            <Button
              size="small"
              icon={<Settings2 size={13} />}
              onClick={() => {
                void loadConfig();
                setSettingsOpen(true);
              }}
            >
              模型设置
            </Button>
          </Space>
        </header>
        <Modal title="Spatial Harness · 本机 Rust 任务" open={jobsOpen} width={runtime?.rustExecution ? 1160 : 660} style={{ top: 30 }} onCancel={() => setJobsOpen(false)}
          footer={<Button loading={loadingJobs} onClick={() => void loadJobs()}>刷新</Button>}>
          {runtime?.rustExecution && <Suspense fallback={<p>正在加载空间处理工具…</p>}><RustTasks /></Suspense>}
          <details open={!runtime?.rustExecution}><summary style={{ cursor: "pointer", marginTop: 12 }}>命令行任务</summary>
          <p>只读列表。请在原工作目录通过命令行继续或取消任务。</p>
          {jobsError ? <p role="alert">无法读取任务，请检查独立程序和数据目录。</p> :
            loadingJobs ? <p>正在读取任务…</p> : !jobs.length ? <p>暂无持久任务</p> :
            <div style={{ maxHeight: "55vh", overflow: "auto" }}>
              {jobs.map(job => (
                <p key={job.runId}>
                  <Tag>{jobStates[job.status] ?? job.status}</Tag>
                  <code>{job.runId}</code> · 版本 {job.revision}
                  {job.requested && (job.requested === "pause" ? " · 已请求暂停" : " · 已请求取消")}
                </p>
              ))}
            </div>}
          </details>
        </Modal>

        <main className="standalone-main">
          <GisAgentPanel transport={transport} mode="standalone" active />
        </main>

        <Modal
          title="独立模式 · 模型设置"
          open={settingsOpen}
          onCancel={() => setSettingsOpen(false)}
          onOk={() => void handleSaveConfig()}
          okText="保存配置"
          cancelText="取消"
          confirmLoading={saving}
          width={560}
          centered
        >
          <div className="standalone-config-form">
            <div className="standalone-config-field">
              <label>Base URL（OpenAI-compatible）</label>
              <Input
                value={baseURL}
                onChange={(event) => setBaseURL(event.target.value)}
                placeholder="https://dashscope.aliyuncs.com/compatible-mode/v1"
              />
            </div>
            <div className="standalone-config-field">
              <label>Model ID</label>
              <Input
                value={model}
                onChange={(event) => setModel(event.target.value)}
                placeholder="例如：qwen3.6-flash / deepseek-chat / gpt-4o"
              />
            </div>
            <div className="standalone-config-field">
              <label>API Key</label>
              <Input.Password
                value={apiKey}
                onChange={(event) => setApiKey(event.target.value)}
                placeholder={config?.apiKeySet && baseURL.trim() === config.baseURL ? "留空保持当前 API Key" : "请输入 API Key（或通过 GIS_AGENT_API_KEY 环境变量提供）"}
                autoComplete="new-password"
              />
            </div>
            <div className="standalone-config-row">
              <div className="standalone-config-field">
                <label>Temperature</label>
                <InputNumber
                  min={0}
                  max={2}
                  step={0.1}
                  style={{ width: "100%" }}
                  value={temperature}
                  onChange={(val) => setTemperature(val ?? 0.2)}
                />
              </div>
              <div className="standalone-config-field">
                <label>Max Tokens</label>
                <InputNumber
                  min={256}
                  max={16384}
                  step={256}
                  style={{ width: "100%" }}
                  value={maxOutputTokens}
                  onChange={(val) => setMaxOutputTokens(val ?? 2048)}
                />
              </div>
              <div className="standalone-config-field">
                <label>超时 (ms)</label>
                <InputNumber
                  min={5000}
                  max={300000}
                  step={5000}
                  style={{ width: "100%" }}
                  value={timeoutMs}
                  onChange={(val) => setTimeoutMs(val ?? 60_000)}
                />
              </div>
            </div>
          </div>
        </Modal>

        <Modal
          title="独立模式 · PostGIS 数据库连接管理"
          open={dbManagerOpen}
          onCancel={() => setDbManagerOpen(false)}
          footer={null}
          width={640}
          centered
        >
          <div className="standalone-config-form">
            {connections.length > 0 ? (
              <div className="standalone-conn-list">
                {connections.map((conn) => (
                  <div key={conn.id} className="standalone-conn-item">
                    <div className="standalone-conn-meta">
                      <b>{conn.name}</b>
                      <span>{conn.user}@{conn.endpoint}{conn.ssl ? " · SSL" : ""}</span>
                    </div>
                    <Space size={6}>
                      <Button
                        size="small"
                        icon={<Play size={12} />}
                        loading={testingConnId === conn.id}
                        onClick={() => void handleTestConnection(conn.id)}
                      >
                        测试
                      </Button>
                      <Button
                        size="small"
                        danger
                        icon={<Trash2 size={12} />}
                        onClick={() => void handleDeleteConnection(conn.id)}
                        aria-label={`删除 ${conn.name}`}
                      />
                    </Space>
                  </div>
                ))}
              </div>
            ) : null}

            <div className="standalone-conn-add">
              <b>新增 PostgreSQL / PostGIS 连接</b>
              <div className="standalone-config-row">
                <div className="standalone-config-field">
                  <label>连接名称</label>
                  <Input value={connName} onChange={(e) => setConnName(e.target.value)} placeholder="例如：本地 PostGIS" />
                </div>
                <div className="standalone-config-field">
                  <label>主机</label>
                  <Input value={connHost} onChange={(e) => setConnHost(e.target.value)} placeholder="127.0.0.1" />
                </div>
                <div className="standalone-config-field">
                  <label>端口</label>
                  <InputNumber min={1} max={65535} style={{ width: "100%" }} value={connPort} onChange={(v) => setConnPort(v ?? 5432)} />
                </div>
              </div>
              <div className="standalone-config-row">
                <div className="standalone-config-field">
                  <label>数据库名</label>
                  <Input value={connDatabase} onChange={(e) => setConnDatabase(e.target.value)} placeholder="postgres" />
                </div>
                <div className="standalone-config-field">
                  <label>用户名</label>
                  <Input value={connUser} onChange={(e) => setConnUser(e.target.value)} placeholder="postgres" />
                </div>
                <div className="standalone-config-field">
                  <label>密码</label>
                  <Input.Password value={connPassword} onChange={(e) => setConnPassword(e.target.value)} placeholder="输入密码" autoComplete="new-password" />
                </div>
              </div>
              <div className="standalone-conn-actions">
                <Space size={8}>
                  <Switch size="small" checked={connSsl} onChange={setConnSsl} />
                  <span>启用 SSL/TLS</span>
                </Space>
                <Button type="primary" size="small" icon={<Plus size={13} />} loading={savingConn} onClick={() => void handleAddConnection()}>
                  保存连接
                </Button>
              </div>
            </div>
          </div>
        </Modal>
      </div>
    </ConfigProvider>
  );
}

import { useEffect, useMemo, useState } from "react";
import { Button, ConfigProvider, Input, InputNumber, Modal, Space, Tag, message } from "antd";
import zhCN from "antd/locale/zh_CN";
import { Globe2, Settings2 } from "lucide-react";
import {
  GisAgentPanel,
  createHttpSseGisAgentTransport,
  type GisAgentRuntimeInfo,
} from "@db-studio/gis-agent-ui";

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
  const [runtime, setRuntime] = useState<GisAgentRuntimeInfo | null>(null);
  const [config, setConfig] = useState<PublicStandaloneConfig | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [saving, setSaving] = useState(false);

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

  useEffect(() => {
    void transport.runtime().then(setRuntime).catch(() => undefined);
    void loadConfig();
  }, [transport]);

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
      message.success("已保存模型配置");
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
            <span className="standalone-brand-icon">
              <Globe2 size={16} />
            </span>
            <div className="standalone-brand-text">
              <b>GIS AI 助手 · 独立运行模式</b>
              <span>Standalone Local Spatial Agent · 基于 @db-studio/gis-agent</span>
            </div>
          </div>

          <Space size={8}>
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
                placeholder={config?.apiKeySet ? "留空保持已保存的 API Key" : "请输入 API Key（或通过 GIS_AGENT_API_KEY 环境变量提供）"}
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
      </div>
    </ConfigProvider>
  );
}

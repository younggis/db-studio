import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Alert,
  Button,
  Checkbox,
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
import { Folder, FolderPlus, Plus, Save, Send, Trash2 } from "lucide-react";
import { isTauriNetDiagAvailable, netdiagBridge } from "./netdiag-bridge";
import { computeLineDiff, joinUrlQuery, splitUrlQuery, tryPrettyJson } from "./http-url-utils";
import type {
  HttpAuthIR,
  HttpBodyIR,
  HttpCollection,
  HttpEnvironmentFile,
  HttpKvItem,
  HttpRequestIR,
  HttpResponseSnapshot,
  StoredHttpRequest,
} from "./netdiag-types";

const { Text } = Typography;

const METHODS = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

function makeEmptyRequest(): HttpRequestIR {
  return {
    id: crypto.randomUUID(),
    name: "New Request",
    method: "GET",
    url: "",
    query: [],
    headers: [],
    body: { type: "None" },
    auth: { type: "None" },
    options: {
      timeout_ms: 30000,
      follow_redirects: true,
      verify_ssl: true,
      proxy_url: null,
      virtual_hosts: [],
    },
  };
}

function KvTableEditor({
  items,
  onChange,
  keyPlaceholder = "Key",
  valuePlaceholder = "Value",
}: {
  items: HttpKvItem[];
  onChange: (next: HttpKvItem[]) => void;
  keyPlaceholder?: string;
  valuePlaceholder?: string;
}) {
  const updateRow = (idx: number, patch: Partial<HttpKvItem>) => {
    const next = items.map((item, i) => (i === idx ? { ...item, ...patch } : item));
    onChange(next);
  };
  return (
    <Space direction="vertical" size={6} style={{ width: "100%" }}>
      {items.map((row, idx) => (
        <div key={idx} className="netdiag-row" style={{ flexWrap: "nowrap" }}>
          <Checkbox
            checked={row.enabled}
            onChange={(e) => updateRow(idx, { enabled: e.target.checked })}
          />
          <Input
            size="small"
            value={row.key}
            placeholder={keyPlaceholder}
            onChange={(e) => updateRow(idx, { key: e.target.value })}
            style={{ width: 200 }}
          />
          <Input
            size="small"
            value={row.value}
            placeholder={valuePlaceholder}
            onChange={(e) => updateRow(idx, { value: e.target.value })}
            style={{ flex: 1 }}
          />
          <Button
            size="small"
            danger
            icon={<Trash2 size={12} />}
            onClick={() => onChange(items.filter((_, i) => i !== idx))}
          />
        </div>
      ))}
      <Button
        size="small"
        icon={<Plus size={12} />}
        onClick={() => onChange([...items, { key: "", value: "", enabled: true }])}
      >
        添加行
      </Button>
    </Space>
  );
}

export function HttpDebuggerPane() {
  const hostAvailable = isTauriNetDiagAvailable();
  const [req, setReq] = useState<HttpRequestIR>(() => makeEmptyRequest());
  const [sending, setSending] = useState(false);
  const [response, setResponse] = useState<HttpResponseSnapshot | null>(null);
  const [collection, setCollection] = useState<HttpCollection>({
    version: 1,
    name: "默认集合",
    folders: [],
    requests: [],
  });
  const [envs, setEnvs] = useState<HttpEnvironmentFile>({
    version: 1,
    active_id: "default",
    environments: [{ id: "default", name: "DEFAULT", variables: [] }],
  });
  const [history, setHistory] = useState<HttpResponseSnapshot[]>([]);
  const [respTab, setRespTab] = useState("pretty");
  const [baseline, setBaseline] = useState<HttpResponseSnapshot | null>(null);
  const [activeFolderId, setActiveFolderId] = useState<string>("");
  const [newFolderName, setNewFolderName] = useState<string>("");

  const loadWorkspace = useCallback(async () => {
    if (!hostAvailable) return;
    try {
      const snap = await netdiagBridge.httpLoadWorkspace();
      setCollection(snap.collection);
      setEnvs(snap.environments);
      setHistory(snap.history);
    } catch (err) {
      message.error(`加载接口工作区失败: ${String(err)}`);
    }
  }, [hostAvailable]);

  useEffect(() => {
    void loadWorkspace();
  }, [loadWorkspace]);

  const activeEnvMap = useMemo(() => {
    const active =
      envs.environments.find((e) => e.id === envs.active_id) ?? envs.environments[0];
    const map: Record<string, string> = {};
    for (const v of active?.variables ?? []) {
      if (v.key.trim()) map[v.key.trim()] = v.value;
    }
    return map;
  }, [envs]);

  const handleUrlChange = (url: string) => {
    const { items } = splitUrlQuery(url);
    setReq((prev) => ({
      ...prev,
      url,
      query: url.includes("?") ? items : prev.query,
    }));
  };

  const handleQueryChange = (items: HttpKvItem[]) => {
    setReq((prev) => {
      const { base } = splitUrlQuery(prev.url);
      return { ...prev, query: items, url: joinUrlQuery(base, items) };
    });
  };

  const handleSend = async () => {
    if (!req.url.trim()) {
      message.warning("请输入请求 URL");
      return;
    }
    setSending(true);
    try {
      const payload: HttpRequestIR = {
        ...req,
        // URL 中已同步 query，避免重复拼接
        query: req.url.includes("?") ? [] : req.query,
      };
      const snap = await netdiagBridge.httpSend(payload, activeEnvMap);
      setResponse(snap);
      setHistory((prev) => [snap, ...prev].slice(0, 100));
    } catch (err) {
      message.error(`请求失败: ${String(err)}`);
    } finally {
      setSending(false);
    }
  };

  const handleSaveRequest = async () => {
    const name = req.name.trim() || req.url.slice(0, 48) || "New Request";
    const item: StoredHttpRequest = {
      id: req.id,
      folder_id: activeFolderId,
      name,
      ir_json: JSON.stringify({ ...req, name }),
    };
    try {
      const next = await netdiagBridge.httpSaveRequest(item);
      setCollection(next);
      message.success("已保存到集合");
    } catch (err) {
      message.error(`保存失败: ${String(err)}`);
    }
  };

  const handleCreateFolder = async () => {
    const name = newFolderName.trim();
    if (!name) return;
    try {
      const next = await netdiagBridge.httpSaveFolder({
        id: crypto.randomUUID(),
        name,
        parent_id: "",
      });
      setCollection(next);
      setNewFolderName("");
    } catch (err) {
      message.error(`新建文件夹失败: ${String(err)}`);
    }
  };

  const handleDeleteFolder = async (folderId: string) => {
    try {
      const next = await netdiagBridge.httpDeleteFolder(folderId);
      setCollection(next);
      if (activeFolderId === folderId) setActiveFolderId("");
    } catch (err) {
      message.error(`删除文件夹失败: ${String(err)}`);
    }
  };

  const handleLoadStored = (stored: StoredHttpRequest) => {
    try {
      const parsed = JSON.parse(stored.ir_json) as HttpRequestIR;
      setReq({ ...makeEmptyRequest(), ...parsed, id: stored.id, name: stored.name });
    } catch {
      message.warning("请求配置解析失败");
    }
  };

  const handleDeleteStored = async (id: string) => {
    try {
      setCollection(await netdiagBridge.httpDeleteRequest(id));
    } catch (err) {
      message.error(`删除失败: ${String(err)}`);
    }
  };

  const activeEnv = envs.environments.find((e) => e.id === envs.active_id) ?? envs.environments[0];
  const handleSaveEnvVars = async (vars: HttpKvItem[]) => {
    const next: HttpEnvironmentFile = {
      ...envs,
      environments: envs.environments.map((e) =>
        e.id === activeEnv?.id
          ? { ...e, variables: vars.map((v) => ({ key: v.key, value: v.value, secret: false })) }
          : e,
      ),
    };
    setEnvs(next);
    if (hostAvailable) {
      await netdiagBridge.httpSaveEnvironments(next).catch(() => undefined);
    }
  };

  const bodyType = req.body.type;
  const setBodyType = (type: HttpBodyIR["type"]) => {
    const next: HttpBodyIR =
      type === "Json"
        ? { type: "Json", data: req.body.type === "Json" ? req.body.data : "{\n  \n}" }
        : type === "Raw"
          ? { type: "Raw", data: { content: "", content_type: "text/plain" } }
          : type === "FormUrlEncoded"
            ? { type: "FormUrlEncoded", data: [] }
            : type === "Binary"
              ? { type: "Binary", data: "" }
              : { type: "None" };
    setReq((prev) => ({ ...prev, body: next }));
  };

  const authType = req.auth.type;
  const setAuthType = (type: HttpAuthIR["type"]) => {
    const next: HttpAuthIR =
      type === "Bearer"
        ? { type: "Bearer", token: "" }
        : type === "Basic"
          ? { type: "Basic", username: "", password: "" }
          : type === "ApiKey"
            ? { type: "ApiKey", key: "X-API-Key", value: "", add_to: "header" }
            : { type: "None" };
    setReq((prev) => ({ ...prev, auth: next }));
  };

  return (
    <div style={{ display: "grid", gridTemplateColumns: "240px 1fr", gap: 10, minHeight: 540 }}>
      {/* Left sidebar: Collections & History */}
      <div
        style={{
          border: "1px solid var(--wb-border, #e2e7e1)",
          borderRadius: 6,
          background: "var(--wb-bg-subtle, #fafbf9)",
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        <div
          style={{
            padding: "8px 10px",
            borderBottom: "1px solid var(--wb-border, #e2e7e1)",
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
          }}
        >
          <Text strong style={{ fontSize: 12 }}>集合 ({collection.requests.length})</Text>
          <Button size="small" icon={<Plus size={12} />} onClick={() => setReq(makeEmptyRequest())}>
            新建
          </Button>
        </div>
        <div style={{ padding: "6px 8px", borderBottom: "1px solid var(--wb-border, #e2e7e1)", display: "flex", gap: 4 }}>
          <Input
            size="small"
            value={newFolderName}
            placeholder="新文件夹名"
            onChange={(e) => setNewFolderName(e.target.value)}
            onPressEnter={() => void handleCreateFolder()}
          />
          <Button size="small" icon={<FolderPlus size={12} />} disabled={!hostAvailable} onClick={() => void handleCreateFolder()} />
        </div>
        <div style={{ maxHeight: 240, overflowY: "auto" }}>
          {collection.folders.map((folder) => {
            const itemsInFolder = collection.requests.filter((r) => r.folder_id === folder.id);
            return (
              <div key={folder.id}>
                <div
                  className={`netdiag-webhook-item ${activeFolderId === folder.id ? "active" : ""}`}
                  style={{ display: "flex", alignItems: "center", gap: 4, padding: "5px 8px" }}
                  onClick={() => setActiveFolderId((cur) => (cur === folder.id ? "" : folder.id))}
                >
                  <Folder size={12} />
                  <Text strong ellipsis style={{ fontSize: 11.5, flex: 1 }}>
                    {folder.name} ({itemsInFolder.length})
                  </Text>
                  <Button
                    size="small"
                    type="text"
                    danger
                    icon={<Trash2 size={11} />}
                    onClick={(e) => {
                      e.stopPropagation();
                      void handleDeleteFolder(folder.id);
                    }}
                  />
                </div>
                {itemsInFolder.map((item) => (
                  <div
                    key={item.id}
                    className={`netdiag-webhook-item ${req.id === item.id ? "active" : ""}`}
                    style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 4, paddingLeft: 22 }}
                    onClick={() => {
                      setActiveFolderId(folder.id);
                      handleLoadStored(item);
                    }}
                  >
                    <Text ellipsis style={{ fontSize: 12, flex: 1 }}>{item.name}</Text>
                    <Button
                      size="small"
                      type="text"
                      danger
                      icon={<Trash2 size={11} />}
                      onClick={(e) => {
                        e.stopPropagation();
                        void handleDeleteStored(item.id);
                      }}
                    />
                  </div>
                ))}
              </div>
            );
          })}
          {collection.requests.filter((r) => !r.folder_id).length === 0 &&
          collection.folders.length === 0 ? (
            <div style={{ padding: 10 }}><Text type="secondary" style={{ fontSize: 11.5 }}>暂无保存请求</Text></div>
          ) : (
            collection.requests
              .filter((r) => !r.folder_id)
              .map((item) => (
                <div
                  key={item.id}
                  className={`netdiag-webhook-item ${req.id === item.id ? "active" : ""}`}
                  style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 4 }}
                  onClick={() => {
                    setActiveFolderId("");
                    handleLoadStored(item);
                  }}
                >
                  <Text ellipsis style={{ fontSize: 12, flex: 1 }}>{item.name}</Text>
                  <Button
                    size="small"
                    type="text"
                    danger
                    icon={<Trash2 size={11} />}
                    onClick={(e) => {
                      e.stopPropagation();
                      void handleDeleteStored(item.id);
                    }}
                  />
                </div>
              ))
          )}
        </div>

        <div
          style={{
            padding: "8px 10px",
            borderTop: "1px solid var(--wb-border, #e2e7e1)",
            borderBottom: "1px solid var(--wb-border, #e2e7e1)",
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
          }}
        >
          <Text strong style={{ fontSize: 12 }}>最近响应 ({history.length})</Text>
          {history.length > 0 && (
            <Button
              size="small"
              type="text"
              danger
              onClick={() => {
                setHistory([]);
                void netdiagBridge.httpClearHistory().catch(() => undefined);
              }}
            >
              清空
            </Button>
          )}
        </div>
        <div style={{ flex: 1, overflowY: "auto", maxHeight: 280 }}>
          {history.length === 0 ? (
            <div style={{ padding: 10 }}><Text type="secondary" style={{ fontSize: 11.5 }}>发送请求后显示历史</Text></div>
          ) : (
            history.map((h) => (
              <div
                key={h.id}
                className="netdiag-webhook-item"
                onClick={() => setResponse(h)}
              >
                <Tag color={h.status >= 200 && h.status < 400 ? "green" : "red"} style={{ marginRight: 4 }}>
                  {h.status || "ERR"}
                </Tag>
                <Text ellipsis style={{ fontSize: 11.5 }}>{h.method} {h.request_name || h.url}</Text>
              </div>
            ))
          )}
        </div>
      </div>

      {/* Main request & response area */}
      <div style={{ display: "flex", flexDirection: "column", gap: 10, minWidth: 0 }}>
        <div className="netdiag-row" style={{ flexWrap: "nowrap" }}>
          <Input
            value={req.name}
            onChange={(e) => setReq((prev) => ({ ...prev, name: e.target.value }))}
            placeholder="请求名称"
            style={{ width: 150 }}
          />
          <Select
            value={req.method}
            onChange={(method) => setReq((prev) => ({ ...prev, method }))}
            style={{ width: 100 }}
            options={METHODS.map((m) => ({ value: m, label: m }))}
          />
          <Input
            value={req.url}
            onChange={(e) => handleUrlChange(e.target.value)}
            placeholder="输入 URL（支持 {{变量}} 与内置 {{$uuid}} / {{$timestamp}}）"
            style={{ flex: 1 }}
            onPressEnter={() => void handleSend()}
          />
          <Button
            type="primary"
            icon={<Send size={13} />}
            loading={sending}
            disabled={!hostAvailable}
            onClick={() => void handleSend()}
          >
            发送
          </Button>
          <Button icon={<Save size={13} />} disabled={!hostAvailable} onClick={() => void handleSaveRequest()}>
            保存
          </Button>
        </div>

        <Tabs
          size="small"
          items={[
            {
              key: "params",
              label: `Params (${req.query.length})`,
              children: <KvTableEditor items={req.query} onChange={handleQueryChange} />,
            },
            {
              key: "headers",
              label: `Headers (${req.headers.length})`,
              children: (
                <KvTableEditor
                  items={req.headers}
                  onChange={(headers) => setReq((prev) => ({ ...prev, headers }))}
                  keyPlaceholder="Header 名"
                  valuePlaceholder="Header 值"
                />
              ),
            },
            {
              key: "body",
              label: "Body",
              children: (
                <Space direction="vertical" size={8} style={{ width: "100%" }}>
                  <Select
                    size="small"
                    value={bodyType}
                    onChange={setBodyType}
                    style={{ width: 180 }}
                    options={[
                      { value: "None", label: "None" },
                      { value: "Json", label: "JSON" },
                      { value: "Raw", label: "Raw Text" },
                      { value: "FormUrlEncoded", label: "Form URL Encoded" },
                      { value: "Binary", label: "Binary (文件路径)" },
                    ]}
                  />
                  {req.body.type === "Json" && (
                    <Input.TextArea
                      rows={5}
                      className="netdiag-mono"
                      value={req.body.data}
                      onChange={(e) =>
                        setReq((prev) => ({ ...prev, body: { type: "Json", data: e.target.value } }))
                      }
                    />
                  )}
                  {req.body.type === "Raw" && (
                    <Input.TextArea
                      rows={5}
                      className="netdiag-mono"
                      value={req.body.data.content}
                      onChange={(e) =>
                        setReq((prev) => ({
                          ...prev,
                          body: {
                            type: "Raw",
                            data: {
                              content: e.target.value,
                              content_type:
                                prev.body.type === "Raw" ? prev.body.data.content_type : "text/plain",
                            },
                          },
                        }))
                      }
                    />
                  )}
                  {req.body.type === "FormUrlEncoded" && (
                    <KvTableEditor
                      items={req.body.data}
                      onChange={(data) =>
                        setReq((prev) => ({ ...prev, body: { type: "FormUrlEncoded", data } }))
                      }
                    />
                  )}
                  {req.body.type === "Binary" && (
                    <Input
                      value={req.body.data}
                      placeholder="本地文件路径"
                      onChange={(e) =>
                        setReq((prev) => ({ ...prev, body: { type: "Binary", data: e.target.value } }))
                      }
                    />
                  )}
                </Space>
              ),
            },
            {
              key: "auth",
              label: "Auth",
              children: (
                <Space direction="vertical" size={8} style={{ width: "100%" }}>
                  <Select
                    size="small"
                    value={authType}
                    onChange={setAuthType}
                    style={{ width: 160 }}
                    options={[
                      { value: "None", label: "无认证" },
                      { value: "Bearer", label: "Bearer Token" },
                      { value: "Basic", label: "Basic Auth" },
                      { value: "ApiKey", label: "API Key" },
                    ]}
                  />
                  {req.auth.type === "Bearer" && (
                    <Input
                      value={req.auth.token}
                      placeholder="Token（支持 {{TOKEN}}）"
                      onChange={(e) =>
                        setReq((prev) => ({ ...prev, auth: { type: "Bearer", token: e.target.value } }))
                      }
                    />
                  )}
                  {req.auth.type === "Basic" && (
                    <div className="netdiag-row">
                      <Input
                        value={req.auth.username}
                        placeholder="用户名"
                        style={{ width: 200 }}
                        onChange={(e) =>
                          setReq((prev) => ({
                            ...prev,
                            auth: {
                              type: "Basic",
                              username: e.target.value,
                              password: prev.auth.type === "Basic" ? prev.auth.password : "",
                            },
                          }))
                        }
                      />
                      <Input.Password
                        value={req.auth.password}
                        placeholder="密码"
                        style={{ width: 200 }}
                        onChange={(e) =>
                          setReq((prev) => ({
                            ...prev,
                            auth: {
                              type: "Basic",
                              username: prev.auth.type === "Basic" ? prev.auth.username : "",
                              password: e.target.value,
                            },
                          }))
                        }
                      />
                    </div>
                  )}
                  {req.auth.type === "ApiKey" && (
                    <div className="netdiag-row">
                      <Input
                        value={req.auth.key}
                        placeholder="Key"
                        style={{ width: 160 }}
                        onChange={(e) =>
                          setReq((prev) => ({
                            ...prev,
                            auth: {
                              type: "ApiKey",
                              key: e.target.value,
                              value: prev.auth.type === "ApiKey" ? prev.auth.value : "",
                              add_to: prev.auth.type === "ApiKey" ? prev.auth.add_to : "header",
                            },
                          }))
                        }
                      />
                      <Input
                        value={req.auth.value}
                        placeholder="Value"
                        style={{ width: 200 }}
                        onChange={(e) =>
                          setReq((prev) => ({
                            ...prev,
                            auth: {
                              type: "ApiKey",
                              key: prev.auth.type === "ApiKey" ? prev.auth.key : "X-API-Key",
                              value: e.target.value,
                              add_to: prev.auth.type === "ApiKey" ? prev.auth.add_to : "header",
                            },
                          }))
                        }
                      />
                      <Select
                        value={req.auth.add_to}
                        style={{ width: 110 }}
                        options={[
                          { value: "header", label: "Header" },
                          { value: "query", label: "Query" },
                        ]}
                        onChange={(add_to) =>
                          setReq((prev) => ({
                            ...prev,
                            auth: {
                              type: "ApiKey",
                              key: prev.auth.type === "ApiKey" ? prev.auth.key : "X-API-Key",
                              value: prev.auth.type === "ApiKey" ? prev.auth.value : "",
                              add_to,
                            },
                          }))
                        }
                      />
                    </div>
                  )}
                </Space>
              ),
            },
            {
              key: "env",
              label: `环境变量 (${activeEnv?.variables.length ?? 0})`,
              children: (
                <KvTableEditor
                  items={(activeEnv?.variables ?? []).map((v) => ({
                    key: v.key,
                    value: v.value,
                    enabled: true,
                  }))}
                  onChange={(items) => void handleSaveEnvVars(items)}
                  keyPlaceholder="变量名（如 BASE_URL）"
                  valuePlaceholder="变量值"
                />
              ),
            },
            {
              key: "settings",
              label: "Settings",
              children: (
                <div className="netdiag-row">
                  <InputNumber
                    min={100}
                    max={300000}
                    value={req.options.timeout_ms}
                    addonBefore="超时(ms)"
                    onChange={(v) =>
                      setReq((prev) => ({
                        ...prev,
                        options: { ...prev.options, timeout_ms: v ?? 30000 },
                      }))
                    }
                  />
                  <Checkbox
                    checked={req.options.follow_redirects}
                    onChange={(e) =>
                      setReq((prev) => ({
                        ...prev,
                        options: { ...prev.options, follow_redirects: e.target.checked },
                      }))
                    }
                  >
                    跟随重定向
                  </Checkbox>
                  <Checkbox
                    checked={req.options.verify_ssl}
                    onChange={(e) =>
                      setReq((prev) => ({
                        ...prev,
                        options: { ...prev.options, verify_ssl: e.target.checked },
                      }))
                    }
                  >
                    校验 SSL 证书
                  </Checkbox>
                </div>
              ),
            },
          ]}
        />

        {/* Response Panel */}
        <div
          style={{
            border: "1px solid var(--wb-border, #e2e7e1)",
            borderRadius: 6,
            padding: 10,
            background: "var(--wb-bg-surface, #ffffff)",
            flex: 1,
          }}
        >
          {response ? (
            <>
              <Space style={{ marginBottom: 8 }} wrap>
                <Tag color={response.status >= 200 && response.status < 400 ? "green" : "red"}>
                  {response.status ? `${response.status} ${response.status_text}` : "请求失败"}
                </Tag>
                <Tag>{response.duration_ms} ms</Tag>
                <Tag>{response.size_bytes} B</Tag>
                {response.is_binary && <Tag color="blue">二进制 / Hex 预览</Tag>}
                {response.content_type && <Text type="secondary">{response.content_type}</Text>}
                <Button
                  size="small"
                  onClick={() => {
                    setBaseline(response);
                    message.success("已设为 Diff 对比基准");
                  }}
                >
                  设为基准
                </Button>
              </Space>
              {response.decode_warning && (
                <Alert type="warning" showIcon message={response.decode_warning} style={{ marginBottom: 8 }} />
              )}
              {response.error && (
                <Alert type="error" showIcon message={response.error} style={{ marginBottom: 8 }} />
              )}
              <Tabs
                size="small"
                activeKey={respTab}
                onChange={setRespTab}
                items={[
                  {
                    key: "pretty",
                    label: "Pretty",
                    children: (
                      <div className="netdiag-console" style={{ maxHeight: 300 }}>
                        {response.is_binary
                          ? response.body
                          : tryPrettyJson(response.body || "<empty>")}
                      </div>
                    ),
                  },
                  {
                    key: "raw",
                    label: "Raw",
                    children: (
                      <div className="netdiag-console" style={{ maxHeight: 300 }}>
                        {response.body || "<empty>"}
                      </div>
                    ),
                  },
                  {
                    key: "headers",
                    label: `Headers (${response.headers.length})`,
                    children: (
                      <Table
                        size="small"
                        pagination={false}
                        rowKey={(r, i) => `${r.key}-${i}`}
                        dataSource={response.headers}
                        columns={[
                          { title: "Header", dataIndex: "key", width: 220 },
                          { title: "Value", dataIndex: "value" },
                        ]}
                      />
                    ),
                  },
                  {
                    key: "cookies",
                    label: `Cookies (${response.cookies.length})`,
                    children: (
                      <Table
                        size="small"
                        pagination={false}
                        rowKey={(r, i) => `${r.key}-${i}`}
                        dataSource={response.cookies}
                        columns={[
                          { title: "Name", dataIndex: "key", width: 220 },
                          { title: "Value", dataIndex: "value" },
                        ]}
                      />
                    ),
                  },
                  {
                    key: "diff",
                    label: baseline ? "Diff (有基准)" : "Diff",
                    children: baseline ? (
                      <div className="netdiag-console" style={{ maxHeight: 300 }}>
                        {computeLineDiff(baseline.body, response.body).map((line, i) => (
                          <div
                            key={i}
                            style={{
                              color:
                                line.kind === "added"
                                  ? "#4ade80"
                                  : line.kind === "removed"
                                    ? "#f87171"
                                    : "#cbd5e1",
                            }}
                          >
                            {line.kind === "added" ? "+ " : line.kind === "removed" ? "- " : "  "}
                            {line.text}
                          </div>
                        ))}
                      </div>
                    ) : (
                      <Text type="secondary">先点击上方「设为基准」，再发送新请求即可逐行对比差异。</Text>
                    ),
                  },
                ]}
              />
            </>
          ) : (
            <Text type="secondary">输入 URL 后点击「发送」查看 HTTP 响应（支持 JSON、文本及 MVT/PBF 等二进制安全预览）。</Text>
          )}
        </div>
      </div>
    </div>
  );
}

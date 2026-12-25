import { useEffect, useMemo, useState } from "react";
import { Alert, Button, Input, Modal, Progress, Space, Tag, message } from "antd";
import Editor from "@monaco-editor/react";
import {
  Copy,
  Edit3,
  FolderOpen,
  Plus,
  Save,
  Server,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import {
  formatBytes,
  isTauriRemoteAvailable,
  protocolLabel,
  remoteApi,
  type EnvironmentTag,
  type RemoteHostProfile,
} from "./remote-bridge";
import { useRemoteStore, type RemoteTab } from "./remote-store";
import { RemoteHostModal } from "./RemoteHostModal";
import { SshTerminalPane } from "./SshTerminalPane";
import { RemoteFileBrowser } from "./RemoteFileBrowser";
import "./remote.css";

function envColor(env?: EnvironmentTag): string {
  switch (env) {
    case "prod":
      return "#dc2626";
    case "staging":
      return "#ea580c";
    case "test":
      return "#2563eb";
    case "dev":
      return "#16a34a";
    default:
      return "#64748b";
  }
}

export function RemoteWorkspacePage() {
  const hosts = useRemoteStore((s) => s.hosts);
  const snippets = useRemoteStore((s) => s.snippets);
  const tabs = useRemoteStore((s) => s.tabs);
  const activeTabId = useRemoteStore((s) => s.activeTabId);
  const transfers = useRemoteStore((s) => s.transfers);
  const hostKeyPrompt = useRemoteStore((s) => s.hostKeyPrompt);

  const setHosts = useRemoteStore((s) => s.setHosts);
  const setSnippets = useRemoteStore((s) => s.setSnippets);
  const openTab = useRemoteStore((s) => s.openTab);
  const updateTab = useRemoteStore((s) => s.updateTab);
  const closeTab = useRemoteStore((s) => s.closeTab);
  const setActiveTab = useRemoteStore((s) => s.setActiveTab);
  const clearFinishedTransfers = useRemoteStore((s) => s.clearFinishedTransfers);
  const setHostKeyPrompt = useRemoteStore((s) => s.setHostKeyPrompt);

  const [filter, setFilter] = useState("");
  const [modalOpen, setModalOpen] = useState(false);
  const [editing, setEditing] = useState<RemoteHostProfile | null>(null);
  const available = isTauriRemoteAvailable();

  async function reload() {
    if (!available) return;
    try {
      const [h, sn] = await Promise.all([remoteApi.listHosts(), remoteApi.listSnippets()]);
      setHosts(h);
      setSnippets(sn);
    } catch (err) {
      message.error(String(err));
    }
  }

  useEffect(() => {
    void reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const grouped = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const map = new Map<string, RemoteHostProfile[]>();
    for (const h of hosts) {
      if (q && !`${h.name} ${h.host} ${h.username} ${h.group ?? ""}`.toLowerCase().includes(q)) {
        continue;
      }
      const key = h.group?.trim() || "未分组";
      const list = map.get(key) ?? [];
      list.push(h);
      map.set(key, list);
    }
    return Array.from(map.entries());
  }, [hosts, filter]);

  function openHost(host: RemoteHostProfile, kind: "ssh" | "fs") {
    const id = `${kind}-${host.id}-${Date.now()}`;
    openTab({
      id,
      kind,
      title: kind === "ssh" ? host.name : `${host.name} · 文件`,
      profileId: host.id,
      protocol: host.protocol,
      environment: host.environment,
      connected: false,
    });
  }

  function handleOpenSftpFromSsh(sshSessionId: string, profileId: string) {
    const host = hosts.find((h) => h.id === profileId);
    openTab({
      id: `fs-reuse-${sshSessionId}-${Date.now()}`,
      kind: "fs",
      title: `${host?.name ?? "SFTP"} · 文件`,
      profileId,
      protocol: "sftp",
      environment: host?.environment,
      fromSshSessionId: sshSessionId,
    });
  }

  function handleOpenEditor(fsSessionId: string, path: string, content: string, sourceTab: RemoteTab) {
    const fileName = path.split("/").pop() || path;
    openTab({
      id: `edit-${fsSessionId}-${path}`,
      kind: "editor",
      title: fileName,
      profileId: sourceTab.profileId,
      protocol: sourceTab.protocol,
      environment: sourceTab.environment,
      fsSessionId,
      remotePath: path,
      content,
      dirty: false,
    });
  }

  async function saveEditorTab(tab: RemoteTab) {
    if (!tab.fsSessionId || !tab.remotePath) return;
    try {
      await remoteApi.fsWriteText(tab.fsSessionId, tab.remotePath, tab.content ?? "");
      updateTab(tab.id, { dirty: false });
      message.success(`已保存 ${tab.remotePath}`);
    } catch (err) {
      message.error(String(err));
    }
  }

  const transferList = Object.values(transfers);

  return (
    <div className="remote-workspace">
      {!available && (
        <Alert
          type="warning"
          banner
          message="当前运行在纯浏览器预览模式，SSH / SFTP / FTP 功能需要通过 Tauri 桌面客户端运行。"
        />
      )}
      <div className="remote-body">
        <aside className="remote-sidebar">
          <div className="remote-sidebar-header">
            <Space size={6}>
              <Server size={14} />
              <span>远程主机</span>
            </Space>
            <Button
              size="small"
              type="primary"
              icon={<Plus size={12} />}
              onClick={() => {
                setEditing(null);
                setModalOpen(true);
              }}
            >
              新建
            </Button>
          </div>
          <div className="remote-sidebar-search">
            <Input
              size="small"
              placeholder="搜索主机 / 分组..."
              allowClear
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
            />
          </div>
          <div className="remote-host-list">
            {grouped.length === 0 && (
              <div className="remote-empty" style={{ padding: 24, fontSize: 12 }}>
                暂无远程主机，点击右上角「新建」添加
              </div>
            )}
            {grouped.map(([group, list]) => (
              <div key={group}>
                <div className="remote-group-label">{group}</div>
                {list.map((h) => (
                  <div
                    key={h.id}
                    className="remote-host-item"
                    onDoubleClick={() => openHost(h, h.protocol === "ssh" ? "ssh" : "fs")}
                  >
                    <div className="remote-host-meta">
                      <div className="remote-host-name">
                        <span className="remote-env-dot" style={{ background: envColor(h.environment) }} />
                        <span>{h.name}</span>
                      </div>
                      <div className="remote-host-sub">
                        {protocolLabel(h.protocol)} · {h.username}@{h.host}:{h.port}
                      </div>
                    </div>
                    <Space size={0}>
                      {h.protocol === "ssh" && (
                        <Button
                          size="small"
                          type="text"
                          title="打开 SSH 终端"
                          icon={<Terminal size={12} />}
                          onClick={() => openHost(h, "ssh")}
                        />
                      )}
                      <Button
                        size="small"
                        type="text"
                        title="打开文件浏览器"
                        icon={<FolderOpen size={12} />}
                        onClick={() => openHost(h, "fs")}
                      />
                      <Button
                        size="small"
                        type="text"
                        title="复制主机"
                        icon={<Copy size={12} />}
                        onClick={async () => {
                          await remoteApi.saveHost({
                            ...h,
                            id: "",
                            name: `${h.name} 副本`,
                          });
                          await reload();
                        }}
                      />
                      <Button
                        size="small"
                        type="text"
                        title="编辑"
                        icon={<Edit3 size={12} />}
                        onClick={() => {
                          setEditing(h);
                          setModalOpen(true);
                        }}
                      />
                      <Button
                        size="small"
                        type="text"
                        danger
                        title="删除"
                        icon={<Trash2 size={12} />}
                        onClick={() => {
                          Modal.confirm({
                            title: "删除远程主机",
                            content: `确定要删除主机「${h.name}」吗？`,
                            okType: "danger",
                            onOk: async () => {
                              await remoteApi.deleteHost(h.id);
                              await reload();
                            },
                          });
                        }}
                      />
                    </Space>
                  </div>
                ))}
              </div>
            ))}
          </div>
        </aside>

        <main className="remote-main">
          {tabs.length > 0 && (
            <div className="remote-tabs-bar">
              {tabs.map((tab) => (
                <div
                  key={tab.id}
                  className={`remote-tab ${tab.id === activeTabId ? "is-active" : ""} ${tab.environment === "prod" ? "is-prod" : ""}`}
                  onClick={() => setActiveTab(tab.id)}
                >
                  {tab.kind === "ssh" ? (
                    <Terminal size={12} />
                  ) : tab.kind === "fs" ? (
                    <FolderOpen size={12} />
                  ) : (
                    <Edit3 size={12} />
                  )}
                  <span>
                    {tab.title}
                    {tab.dirty ? " *" : ""}
                  </span>
                  <X
                    size={12}
                    style={{ opacity: 0.65 }}
                    onClick={(e) => {
                      e.stopPropagation();
                      closeTab(tab.id);
                    }}
                  />
                </div>
              ))}
            </div>
          )}

          <div className="remote-tab-content">
            {tabs.length === 0 && (
              <div className="remote-empty">
                <Terminal size={36} strokeWidth={1.5} />
                <div>双击左侧主机或点击快捷图标，打开 SSH 终端或 SFTP / FTP 文件浏览器</div>
              </div>
            )}

            {tabs.map((tab) => {
              const isActive = tab.id === activeTabId;
              if (tab.kind === "ssh") {
                return (
                  <SshTerminalPane
                    key={tab.id}
                    tab={tab}
                    active={isActive}
                    snippets={snippets}
                    onOpenSftpFromSsh={handleOpenSftpFromSsh}
                  />
                );
              }
              if (tab.kind === "fs") {
                return (
                  <RemoteFileBrowser
                    key={tab.id}
                    tab={tab}
                    active={isActive}
                    onOpenEditor={handleOpenEditor}
                  />
                );
              }
              return (
                <div
                  key={tab.id}
                  style={{ display: isActive ? "flex" : "none", flexDirection: "column", flex: 1, minHeight: 0 }}
                >
                  <div className="remote-toolbar">
                    <Tag>{tab.remotePath}</Tag>
                    <Button
                      size="small"
                      type="primary"
                      icon={<Save size={13} />}
                      onClick={() => void saveEditorTab(tab)}
                    >
                      保存 (Ctrl+S)
                    </Button>
                  </div>
                  <div style={{ flex: 1, minHeight: 0 }}>
                    <Editor
                      height="100%"
                      value={tab.content ?? ""}
                      onChange={(val) => updateTab(tab.id, { content: val ?? "", dirty: true })}
                      options={{ minimap: { enabled: false }, fontSize: 13 }}
                    />
                  </div>
                </div>
              );
            })}
          </div>

          {transferList.length > 0 && (
            <div className="remote-transfer-bar">
              <div style={{ display: "flex", justifyContent: "space-between", marginBottom: 4 }}>
                <b>传输队列 ({transferList.length})</b>
                <Button size="small" type="link" onClick={clearFinishedTransfers}>
                  清理已完成
                </Button>
              </div>
              {transferList.map((t) => {
                const pct = t.bytesTotal > 0 ? Math.round((t.bytesDone / t.bytesTotal) * 100) : t.status === "done" ? 100 : 0;
                return (
                  <div key={t.transferId} className="remote-transfer-row">
                    <Tag color={t.direction === "upload" ? "blue" : "cyan"}>
                      {t.direction === "upload" ? "上传" : "下载"}
                    </Tag>
                    <span style={{ maxWidth: 260, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {t.remotePath}
                    </span>
                    <Progress
                      percent={pct}
                      size="small"
                      status={t.status === "error" ? "exception" : t.status === "done" ? "success" : "active"}
                      style={{ flex: 1, maxWidth: 220, margin: 0 }}
                    />
                    <span style={{ width: 90, fontSize: 11, color: "#64748b" }}>
                      {t.status === "running" ? `${formatBytes(t.speedBps)}/s` : t.status}
                    </span>
                    {t.status === "running" && (
                      <Button size="small" danger onClick={() => void remoteApi.fsCancelTransfer(t.transferId)}>
                        取消
                      </Button>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </main>
      </div>

      <RemoteHostModal
        open={modalOpen}
        editing={editing}
        onCancel={() => setModalOpen(false)}
        onSaved={async () => {
          setModalOpen(false);
          await reload();
        }}
      />

      <Modal
        open={Boolean(hostKeyPrompt)}
        title={
          hostKeyPrompt?.expectedFingerprint
            ? "⚠ 警告：SSH 主机指纹已变更！"
            : "首次连接：确认 SSH 主机指纹"
        }
        okText="信任并继续连接"
        okType={hostKeyPrompt?.expectedFingerprint ? "danger" : "primary"}
        cancelText="取消"
        onCancel={() => setHostKeyPrompt(null)}
        onOk={async () => {
          if (!hostKeyPrompt) return;
          const p = hostKeyPrompt;
          setHostKeyPrompt(null);
          await remoteApi.trustFingerprint(p.profileId, p.actualFingerprint);
          if (p.pendingTabId) {
            updateTab(p.pendingTabId, {
              acceptedFingerprint: p.actualFingerprint,
            } as Partial<RemoteTab>);
          }
          await reload();
        }}
      >
        {hostKeyPrompt && (
          <Space direction="vertical" style={{ width: "100%" }}>
            <Alert
              type={hostKeyPrompt.expectedFingerprint ? "error" : "info"}
              showIcon
              message={
                hostKeyPrompt.expectedFingerprint
                  ? "服务器公钥与本地记录不一致，可能存在中间人攻击或服务器重装。"
                  : "首次连接该主机，请核对以下 SHA256 指纹："
              }
            />
            <div>主机：{hostKeyPrompt.host}:{hostKeyPrompt.port}</div>
            {hostKeyPrompt.keyType && <div>算法：{hostKeyPrompt.keyType}</div>}
            {hostKeyPrompt.expectedFingerprint && (
              <div>已记录指纹：<code>{hostKeyPrompt.expectedFingerprint}</code></div>
            )}
            <div>当前指纹：<code>{hostKeyPrompt.actualFingerprint}</code></div>
          </Space>
        )}
      </Modal>
    </div>
  );
}

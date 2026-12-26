import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Checkbox, Input, Modal, Space, Table, Tag, message } from "antd";
import {
  ArrowUp,
  Download,
  Edit3,
  FileText,
  Folder,
  FolderOpen,
  FolderPlus,
  RefreshCw,
  Trash2,
  Upload,
} from "lucide-react";
import {
  RemoteChannel,
  formatBytes,
  formatPermissions,
  joinRemotePath,
  parentRemotePath,
  parseRemoteError,
  remoteApi,
  type RemoteEntry,
  type TransferProgress,
} from "./remote-bridge";
import { useRemoteStore, type RemoteTab } from "./remote-store";

interface RemoteFileBrowserProps {
  tab: RemoteTab;
  active: boolean;
  onOpenEditor: (fsSessionId: string, path: string, content: string, tab: RemoteTab) => void;
}

const MAX_RENDER_ENTRIES = 2000; // Web edition threshold per spec

interface LocalEntry {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
}

async function nativeInvoke<T>(channel: string, args: unknown[] = []): Promise<T | null> {
  const internals = (window as unknown as {
    __TAURI_INTERNALS__?: { invoke: (cmd: string, payload: Record<string, unknown>) => Promise<T> };
  }).__TAURI_INTERNALS__;
  if (!internals?.invoke) return null;
  const res = await internals.invoke("invoke_ipc", { channel, args });
  return res ?? null;
}

function parentLocalDir(dir: string): string {
  const clean = dir.replace(/[\\/]+$/, "");
  const sep = Math.max(clean.lastIndexOf("/"), clean.lastIndexOf("\\"));
  if (sep <= 0) return clean;
  if (sep === 2 && /^[A-Za-z]:/.test(clean)) return `${clean.slice(0, 2)}\\`;
  return clean.slice(0, sep);
}

export function RemoteFileBrowser({ tab, active, onOpenEditor }: RemoteFileBrowserProps) {
  const updateTab = useRemoteStore((s) => s.updateTab);
  const upsertTransfer = useRemoteStore((s) => s.upsertTransfer);
  const setHostKeyPrompt = useRemoteStore((s) => s.setHostKeyPrompt);
  const [fsSessionId, setFsSessionId] = useState<string | undefined>(tab.fsSessionId);
  const [cwd, setCwd] = useState(tab.initialDir ?? "/");
  const [pathInput, setPathInput] = useState(tab.initialDir ?? "/");
  const [entries, setEntries] = useState<RemoteEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [filter, setFilter] = useState("");
  const [showHidden, setShowHidden] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [chmodTarget, setChmodTarget] = useState<RemoteEntry | null>(null);
  const [chmodValue, setChmodValue] = useState("755");
  const [renameTarget, setRenameTarget] = useState<RemoteEntry | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [mkdirOpen, setMkdirOpen] = useState(false);
  const [mkdirName, setMkdirName] = useState("");
  const [selectedPaths, setSelectedPaths] = useState<string[]>([]);
  const [lastSelectedIndex, setLastSelectedIndex] = useState<number | null>(null);
  const [uploadModalOpen, setUploadModalOpen] = useState(false);
  const [uploadPathsText, setUploadPathsText] = useState("");
  const [batchDownloadOpen, setBatchDownloadOpen] = useState(false);
  const [batchDownloadDir, setBatchDownloadDir] = useState("");
  const [showLocalPane, setShowLocalPane] = useState(true);
  const [localDir, setLocalDir] = useState("");
  const [localEntries, setLocalEntries] = useState<LocalEntry[]>([]);
  const [selectedLocalPaths, setSelectedLocalPaths] = useState<string[]>([]);
  const containerRef = useRef<HTMLDivElement | null>(null);

  const loadLocalDir = useCallback(async (dir = "") => {
    try {
      const res = await nativeInvoke<{ dir: string; entries: LocalEntry[] }>("files:list-dir", [dir]);
      if (res) {
        setLocalDir(res.dir);
        setLocalEntries(res.entries);
        setSelectedLocalPaths([]);
      }
    } catch (err) {
      message.error(err instanceof Error ? `读取本地目录失败：${err.message}` : "读取本地目录失败");
    }
  }, []);

  useEffect(() => {
    if (active && showLocalPane && localEntries.length === 0 && !localDir) {
      void loadLocalDir("");
    }
  }, [active, showLocalPane, localEntries.length, localDir, loadLocalDir]);

  const loadDir = useCallback(async (sid: string, dir: string) => {
    setLoading(true);
    try {
      const list = await remoteApi.fsList(sid, dir);
      setEntries(list);
      setCwd(dir);
      setPathInput(dir);
      setSelectedPaths([]);
      setLastSelectedIndex(null);
    } catch (err) {
      message.error(parseRemoteError(err).message);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    async function init() {
      if (tab.fsSessionId) {
        setFsSessionId(tab.fsSessionId);
        await loadDir(tab.fsSessionId, tab.initialDir ?? "/");
        return;
      }
      setLoading(true);
      try {
        const pendingTrust = (tab as RemoteTab & { acceptedFingerprint?: string }).acceptedFingerprint;
        const res = await remoteApi.fsOpen({
          profileId: tab.fromSshSessionId ? undefined : tab.profileId,
          fromSshSessionId: tab.fromSshSessionId,
          acceptFingerprint: pendingTrust,
        });
        if (cancelled) {
          void remoteApi.fsClose(res.fsSessionId);
          return;
        }
        setFsSessionId(res.fsSessionId);
        updateTab(tab.id, { fsSessionId: res.fsSessionId, initialDir: res.initialDir, connected: true });
        await loadDir(res.fsSessionId, res.initialDir || "/");
      } catch (err) {
        if (cancelled) return;
        const payload = parseRemoteError(err);
        if (
          (payload.code === "HOST_KEY_UNKNOWN" || payload.code === "HOST_KEY_MISMATCH") &&
          payload.actualFingerprint
        ) {
          setHostKeyPrompt({
            profileId: tab.profileId,
            host: payload.host ?? "",
            port: payload.port ?? 22,
            keyType: payload.keyType,
            expectedFingerprint: payload.expectedFingerprint,
            actualFingerprint: payload.actualFingerprint,
            mode: "fs",
            pendingTabId: tab.id,
          });
        } else {
          message.error(payload.message);
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    }
    void init();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.id, (tab as RemoteTab & { acceptedFingerprint?: string }).acceptedFingerprint]);

  const visibleEntries = useMemo(() => {
    const q = filter.trim().toLowerCase();
    return entries.filter((e) => {
      if (!showHidden && e.name.startsWith(".")) return false;
      if (q && !e.name.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [entries, filter, showHidden]);

  const truncated = visibleEntries.length > MAX_RENDER_ENTRIES;
  const displayed = truncated ? visibleEntries.slice(0, MAX_RENDER_ENTRIES) : visibleEntries;

  const selectedPathSet = useMemo(() => new Set(selectedPaths), [selectedPaths]);
  const selectedFileEntries = useMemo(
    () => displayed.filter((e) => !e.isDir && selectedPathSet.has(e.path)),
    [displayed, selectedPathSet],
  );

  // Keyboard shortcuts: Ctrl/Cmd+A select all, Escape clear selection
  useEffect(() => {
    if (!active) return;
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const inEditable =
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.isContentEditable);
      if (inEditable) return;
      if (document.querySelector(".ant-modal-wrap:not([style*='display: none'])")) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
        e.preventDefault();
        setSelectedPaths(displayed.map((item) => item.path));
        if (displayed.length > 0) setLastSelectedIndex(0);
      } else if (e.key === "Escape" && selectedPaths.length > 0) {
        setSelectedPaths([]);
        setLastSelectedIndex(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [active, displayed, selectedPaths.length]);

  function handleRowSelectClick(
    index: number,
    entry: RemoteEntry,
    e: React.MouseEvent<HTMLElement>,
  ) {
    // Ignore clicks originating from interactive controls inside the row
    const target = e.target as HTMLElement | null;
    if (target?.closest("button, a, .ant-checkbox-wrapper")) return;
    const isMeta = e.ctrlKey || e.metaKey;
    if (e.shiftKey && lastSelectedIndex !== null) {
      const start = Math.min(lastSelectedIndex, index);
      const end = Math.max(lastSelectedIndex, index);
      const rangePaths = displayed.slice(start, end + 1).map((item) => item.path);
      if (isMeta) {
        const merged = new Set(selectedPaths);
        for (const p of rangePaths) merged.add(p);
        setSelectedPaths(Array.from(merged));
      } else {
        setSelectedPaths(rangePaths);
      }
      return;
    }
    if (isMeta) {
      setSelectedPaths((prev) =>
        prev.includes(entry.path) ? prev.filter((p) => p !== entry.path) : [...prev, entry.path],
      );
      setLastSelectedIndex(index);
      return;
    }
    setSelectedPaths([entry.path]);
    setLastSelectedIndex(index);
  }

  async function startBatchUploadPaths(rawPaths: string[]) {
    if (!fsSessionId) return;
    const cleaned = rawPaths.map((s) => s.trim().replace(/^["']|["']$/g, "")).filter(Boolean);
    if (cleaned.length === 0) return;
    for (const localPath of cleaned) {
      const name = localPath.split(/[\\/]/).pop() || "upload.bin";
      await startUploadLocalPath(localPath, name);
    }
  }

  async function startBatchDownloadToDir(dir: string) {
    if (!fsSessionId) return;
    const targetDir = dir.trim().replace(/[\\/]+$/, "");
    if (!targetDir) return;
    const sep = targetDir.includes("\\") ? "\\" : "/";
    const skippedDirs = selectedPaths.length - selectedFileEntries.length;
    if (skippedDirs > 0) {
      message.info(`已跳过 ${skippedDirs} 个目录，仅批量下载 ${selectedFileEntries.length} 个文件。`);
    }
    for (const entry of selectedFileEntries) {
      const dst = `${targetDir}${sep}${entry.name}`;
      const ch = new RemoteChannel<TransferProgress>((p) => upsertTransfer(p));
      try {
        await remoteApi.fsDownload(fsSessionId, entry.path, dst, ch);
      } catch (err) {
        ch.close();
        message.error(`${entry.name}: ${parseRemoteError(err).message}`);
      }
    }
  }

  async function startUploadLocalPath(localPath: string, name: string) {
    if (!fsSessionId) return;
    const remotePath = joinRemotePath(cwd, name);
    const ch = new RemoteChannel<TransferProgress>((p) => {
      upsertTransfer(p);
      if (p.status === "done") {
        void loadDir(fsSessionId, cwd);
      }
    });
    try {
      await remoteApi.fsUpload(fsSessionId, localPath, remotePath, ch);
    } catch (err) {
      ch.close();
      message.error(parseRemoteError(err).message);
    }
  }

  async function handleOpenEntry(entry: RemoteEntry) {
    if (!fsSessionId) return;
    if (entry.isDir) {
      await loadDir(fsSessionId, entry.path);
      return;
    }
    try {
      const text = await remoteApi.fsReadText(fsSessionId, entry.path);
      onOpenEditor(fsSessionId, entry.path, text, tab);
    } catch (err) {
      message.warning(parseRemoteError(err).message);
    }
  }

  async function handleDownload(entry: RemoteEntry) {
    if (!fsSessionId) return;
    let targetDir: string | null = null;
    try {
      targetDir = await nativeInvoke<string | null>("files:open-folder", []);
    } catch {
      targetDir = null;
    }
    let localPath = targetDir
      ? `${targetDir.replace(/[\\/]+$/, "")}${targetDir.includes("\\") ? "\\" : "/"}${entry.name}`
      : window.prompt("输入本地保存完整路径：", entry.name);
    if (!localPath) return;
    const ch = new RemoteChannel<TransferProgress>((p) => upsertTransfer(p));
    try {
      await remoteApi.fsDownload(fsSessionId, entry.path, localPath, ch);
    } catch (err) {
      ch.close();
      message.error(parseRemoteError(err).message);
    }
  }

  function handleDelete(entry: RemoteEntry) {
    if (!fsSessionId) return;
    Modal.confirm({
      title: entry.isDir ? "确认递归删除目录" : "确认删除文件",
      content: `确定要删除 ${entry.path} 吗？此操作不可撤销。`,
      okText: "删除",
      okType: "danger",
      cancelText: "取消",
      onOk: async () => {
        try {
          await remoteApi.fsRemove(fsSessionId, entry.path, entry.isDir);
          message.success("已删除");
          await loadDir(fsSessionId, cwd);
        } catch (err) {
          message.error(parseRemoteError(err).message);
        }
      },
    });
  }

  return (
    <div
      ref={containerRef}
      tabIndex={-1}
      className={`remote-fs-wrap ${dragOver ? "is-dragover" : ""}`}
      style={{ display: active ? "flex" : "none", outline: "none" }}
      onDragOver={(e) => {
        e.preventDefault();
        setDragOver(true);
      }}
      onDragLeave={() => setDragOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setDragOver(false);
        const files = Array.from(e.dataTransfer.files);
        for (const f of files) {
          const p = (f as File & { path?: string }).path;
          if (p) {
            void startUploadLocalPath(p, f.name);
          } else {
            message.warning(`浏览器拖放未提供本地绝对路径: ${f.name}，请使用上传按钮输入路径`);
          }
        }
      }}
    >
      {tab.environment === "prod" && (
        <div className="remote-env-banner">⚠ 生产环境文件系统 — 删除/覆盖/改权操作将写入审计日志</div>
      )}
      <div className="remote-toolbar">
        <Button
          size="small"
          icon={<ArrowUp size={13} />}
          disabled={!fsSessionId || cwd === "/"}
          onClick={() => fsSessionId && void loadDir(fsSessionId, parentRemotePath(cwd))}
        />
        <Input
          size="small"
          style={{ width: 260 }}
          value={pathInput}
          onChange={(e) => setPathInput(e.target.value)}
          onPressEnter={() => fsSessionId && void loadDir(fsSessionId, pathInput || "/")}
        />
        <Button
          size="small"
          icon={<RefreshCw size={13} />}
          disabled={!fsSessionId}
          onClick={() => fsSessionId && void loadDir(fsSessionId, cwd)}
        >
          刷新
        </Button>
        <Button
          size="small"
          icon={<FolderPlus size={13} />}
          disabled={!fsSessionId}
          onClick={() => {
            setMkdirName("");
            setMkdirOpen(true);
          }}
        >
          新建目录
        </Button>
        <Button
          size="small"
          type="primary"
          icon={<Upload size={13} />}
          disabled={!fsSessionId}
          onClick={async () => {
            try {
              const picked = await nativeInvoke<string[]>("files:open-any-files", []);
              if (picked && picked.length > 0) {
                await startBatchUploadPaths(picked);
                return;
              }
              if (picked !== null) return;
            } catch {
              // Fall back to manual path modal
            }
            setUploadPathsText("");
            setUploadModalOpen(true);
          }}
        >
          上传文件
        </Button>
        <Button
          size="small"
          icon={<Download size={13} />}
          disabled={!fsSessionId || selectedFileEntries.length === 0}
          onClick={async () => {
            try {
              const dir = await nativeInvoke<string | null>("files:open-folder", []);
              if (dir) {
                await startBatchDownloadToDir(dir);
                return;
              }
              if (dir === null) return;
            } catch {
              // Fall back to manual directory modal
            }
            setBatchDownloadDir("");
            setBatchDownloadOpen(true);
          }}
        >
          批量下载{selectedFileEntries.length > 0 ? ` (${selectedFileEntries.length})` : ""}
        </Button>
        <Button
          size="small"
          icon={<FolderPlus size={13} />}
          disabled={!fsSessionId}
          onClick={async () => {
            if (!fsSessionId) return;
            let dir: string | null = null;
            try {
              dir = await nativeInvoke<string | null>("files:open-folder", []);
            } catch {
              dir = window.prompt("输入要上传的本地目录完整路径：");
            }
            if (dir) {
              const name = dir.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || "folder";
              const ch = new RemoteChannel<TransferProgress>((p) => {
                upsertTransfer(p);
                if (p.status === "done") void loadDir(fsSessionId, cwd);
              });
              void remoteApi.fsUploadDir(fsSessionId, dir, joinRemotePath(cwd, name), ch).catch((err) => {
                ch.close();
                message.error(parseRemoteError(err).message);
              });
            }
          }}
        >
          上传目录
        </Button>
        <Checkbox checked={showHidden} onChange={(e) => setShowHidden(e.target.checked)}>
          隐藏文件
        </Checkbox>
        <Checkbox checked={showLocalPane} onChange={(e) => setShowLocalPane(e.target.checked)}>
          本地目录
        </Checkbox>
        {selectedPaths.length > 0 && (
          <Tag
            color="blue"
            closable
            onClose={() => {
              setSelectedPaths([]);
              setLastSelectedIndex(null);
            }}
            style={{ marginInlineEnd: 0 }}
          >
            已选 {selectedPaths.length} 项
          </Tag>
        )}
        <span className="remote-select-hint">支持 Ctrl/Shift 多选、Ctrl+A 全选、拖放多文件上传</span>
        <Input
          size="small"
          placeholder="过滤文件名..."
          style={{ width: 150, marginLeft: "auto" }}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
      </div>

      {truncated && (
        <div style={{ padding: "4px 10px", fontSize: 12, background: "#fef3c7", color: "#92400e" }}>
          当前目录共 {visibleEntries.length} 项，已截断显示前 {MAX_RENDER_ENTRIES} 项，请使用过滤框缩小范围。
        </div>
      )}

      <div className="remote-fs-split">
        {showLocalPane && (
          <aside className="remote-local-pane">
            <div className="remote-local-head">
              <strong>本地目录</strong>
              <Space size={4}>
                <Button
                  size="small"
                  icon={<ArrowUp size={12} />}
                  onClick={() => localDir && void loadLocalDir(parentLocalDir(localDir))}
                >
                  上级
                </Button>
                <Button
                  size="small"
                  icon={<FolderOpen size={12} />}
                  onClick={async () => {
                    const dir = await nativeInvoke<string | null>("files:open-folder", []);
                    if (dir) void loadLocalDir(dir);
                  }}
                >
                  选择
                </Button>
                <Button
                  size="small"
                  icon={<RefreshCw size={12} />}
                  onClick={() => void loadLocalDir(localDir)}
                />
              </Space>
            </div>
            <div className="remote-local-actions">
              <Button
                size="small"
                type="primary"
                icon={<Upload size={12} />}
                disabled={!fsSessionId || selectedLocalPaths.length === 0}
                onClick={async () => {
                  if (!fsSessionId) return;
                  const chosen = localEntries.filter((e) => selectedLocalPaths.includes(e.path));
                  for (const item of chosen) {
                    if (item.isDir) {
                      const ch = new RemoteChannel<TransferProgress>((p) => {
                        upsertTransfer(p);
                        if (p.status === "done") void loadDir(fsSessionId, cwd);
                      });
                      await remoteApi.fsUploadDir(fsSessionId, item.path, joinRemotePath(cwd, item.name), ch).catch((err) => {
                        ch.close();
                        message.error(`${item.name}: ${parseRemoteError(err).message}`);
                      });
                    } else {
                      await startUploadLocalPath(item.path, item.name);
                    }
                  }
                }}
              >
                批量上传{selectedLocalPaths.length > 0 ? ` (${selectedLocalPaths.length})` : ""}
              </Button>
              {selectedLocalPaths.length > 0 && (
                <Button size="small" onClick={() => setSelectedLocalPaths([])}>清空</Button>
              )}
            </div>
            <div className="remote-local-path" title={localDir}>{localDir || "加载中..."}</div>
            <div className="remote-local-table">
              <Table<LocalEntry>
                rowKey="path"
                size="small"
                pagination={false}
                dataSource={localEntries}
                rowSelection={{
                  selectedRowKeys: selectedLocalPaths,
                  onChange: (keys) => setSelectedLocalPaths(keys.map(String)),
                  columnWidth: 32,
                }}
                onRow={(rec) => ({
                  onDoubleClick: () => {
                    if (rec.isDir) void loadLocalDir(rec.path);
                  },
                })}
                columns={[
                  {
                    title: "名称",
                    dataIndex: "name",
                    ellipsis: true,
                    render: (name: string, r) => (
                      <Space size={5}>
                        {r.isDir ? <Folder size={13} color="#0284c7" /> : <FileText size={13} color="#64748b" />}
                        <span style={{ fontSize: 12 }}>{name}</span>
                      </Space>
                    ),
                  },
                  {
                    title: "大小",
                    dataIndex: "size",
                    width: 68,
                    render: (s: number, r) => (r.isDir ? "-" : formatBytes(s)),
                  },
                  {
                    title: "操作",
                    width: 56,
                    render: (_: unknown, r) => (
                      <Button
                        size="small"
                        disabled={!fsSessionId}
                        onClick={() => {
                          if (!fsSessionId) return;
                          if (r.isDir) {
                            const ch = new RemoteChannel<TransferProgress>((p) => {
                              upsertTransfer(p);
                              if (p.status === "done") void loadDir(fsSessionId, cwd);
                            });
                            void remoteApi.fsUploadDir(fsSessionId, r.path, joinRemotePath(cwd, r.name), ch);
                          } else {
                            void startUploadLocalPath(r.path, r.name);
                          }
                        }}
                      >
                        上传
                      </Button>
                    ),
                  },
                ]}
              />
            </div>
          </aside>
        )}

      <div className="remote-fs-table">
        <Table<RemoteEntry>
          rowKey="path"
          size="small"
          loading={loading}
          pagination={false}
          dataSource={displayed}
          rowClassName={(record) => (selectedPathSet.has(record.path) ? "remote-row-selected" : "")}
          rowSelection={{
            selectedRowKeys: selectedPaths,
            onChange: (keys) => {
              setSelectedPaths(keys.map(String));
            },
            columnWidth: 36,
          }}
          onRow={(record, index) => ({
            onClick: (e) => handleRowSelectClick(index ?? 0, record, e),
            onDoubleClick: () => void handleOpenEntry(record),
          })}
          columns={[
            {
              title: "名称",
              dataIndex: "name",
              ellipsis: true,
              render: (name: string, r) => (
                <Space size={6}>
                  {r.isDir ? <Folder size={14} color="#0284c7" /> : <FileText size={14} color="#64748b" />}
                  <span>{name}</span>
                  {r.isSymlink && <Tag style={{ fontSize: 10, lineHeight: "14px" }}>链接</Tag>}
                </Space>
              ),
            },
            {
              title: "大小",
              dataIndex: "size",
              width: 100,
              render: (s: number, r) => (r.isDir ? "-" : formatBytes(s)),
            },
            {
              title: "修改时间",
              dataIndex: "modifiedAt",
              width: 165,
              render: (ts?: number) => (ts ? new Date(ts * 1000).toLocaleString() : "-"),
            },
            {
              title: "权限",
              dataIndex: "permissions",
              width: 100,
              render: (p?: number) => <code style={{ fontSize: 11 }}>{formatPermissions(p)}</code>,
            },
            {
              title: "操作",
              width: 185,
              render: (_: unknown, r) => (
                <Space size={4}>
                  {!r.isDir && (
                    <>
                      <Button size="small" type="text" icon={<Edit3 size={12} />} onClick={() => void handleOpenEntry(r)} />
                      <Button size="small" type="text" icon={<Download size={12} />} onClick={() => void handleDownload(r)} />
                    </>
                  )}
                  <Button
                    size="small"
                    type="text"
                    onClick={() => {
                      setRenameTarget(r);
                      setRenameValue(r.name);
                    }}
                  >
                    重命名
                  </Button>
                  {tab.protocol === "ssh" || tab.protocol === "sftp" ? (
                    <Button
                      size="small"
                      type="text"
                      onClick={() => {
                        setChmodTarget(r);
                        setChmodValue(r.permissions !== undefined ? (r.permissions & 0o777).toString(8) : "755");
                      }}
                    >
                      权限
                    </Button>
                  ) : null}
                  <Button size="small" type="text" danger icon={<Trash2 size={12} />} onClick={() => handleDelete(r)} />
                </Space>
              ),
            },
          ]}
        />
      </div>
      </div>

      <Modal
        open={mkdirOpen}
        title="新建目录"
        onCancel={() => setMkdirOpen(false)}
        onOk={async () => {
          if (!fsSessionId || !mkdirName.trim()) return;
          try {
            await remoteApi.fsMkdir(fsSessionId, joinRemotePath(cwd, mkdirName.trim()));
            setMkdirOpen(false);
            await loadDir(fsSessionId, cwd);
          } catch (err) {
            message.error(parseRemoteError(err).message);
          }
        }}
      >
        <Input value={mkdirName} onChange={(e) => setMkdirName(e.target.value)} placeholder="目录名称" />
      </Modal>

      <Modal
        open={Boolean(renameTarget)}
        title="重命名"
        onCancel={() => setRenameTarget(null)}
        onOk={async () => {
          if (!fsSessionId || !renameTarget || !renameValue.trim()) return;
          try {
            await remoteApi.fsRename(
              fsSessionId,
              renameTarget.path,
              joinRemotePath(parentRemotePath(renameTarget.path), renameValue.trim()),
            );
            setRenameTarget(null);
            await loadDir(fsSessionId, cwd);
          } catch (err) {
            message.error(parseRemoteError(err).message);
          }
        }}
      >
        <Input value={renameValue} onChange={(e) => setRenameValue(e.target.value)} />
      </Modal>

      <Modal
        open={chmodTarget !== null}
        title="修改权限 (八进制)"
        onCancel={() => setChmodTarget(null)}
        onOk={async () => {
          if (!fsSessionId || !chmodTarget) return;
          const mode = parseInt(chmodValue, 8);
          if (Number.isNaN(mode)) {
            message.warning("请输入有效八进制权限，如 755 或 644");
            return;
          }
          try {
            await remoteApi.fsChmod(fsSessionId, chmodTarget.path, mode);
            setChmodTarget(null);
            await loadDir(fsSessionId, cwd);
          } catch (err) {
            message.error(parseRemoteError(err).message);
          }
        }}
      >
        <Input value={chmodValue} onChange={(e) => setChmodValue(e.target.value)} placeholder="755" />
      </Modal>

      <Modal
        open={uploadModalOpen}
        title="批量上传文件"
        okText="开始上传"
        cancelText="取消"
        onCancel={() => setUploadModalOpen(false)}
        onOk={async () => {
          const paths = uploadPathsText.split(/\r?\n|;/).map((s) => s.trim()).filter(Boolean);
          if (paths.length === 0) {
            message.warning("请输入至少一个本地文件完整路径");
            return;
          }
          setUploadModalOpen(false);
          await startBatchUploadPaths(paths);
        }}
      >
        <div style={{ fontSize: 12, color: "var(--text-muted, #64748b)", marginBottom: 8 }}>
          每行输入一个本地文件完整路径（也支持用分号分隔，或直接将多个文件拖放到列表区域）：
        </div>
        <Input.TextArea
          rows={5}
          value={uploadPathsText}
          onChange={(e) => setUploadPathsText(e.target.value)}
          placeholder={"C:\\data\\a.geojson\nC:\\data\\b.shp"}
        />
      </Modal>

      <Modal
        open={batchDownloadOpen}
        title={`批量下载 (${selectedFileEntries.length} 个文件)`}
        okText="开始下载"
        cancelText="取消"
        onCancel={() => setBatchDownloadOpen(false)}
        onOk={async () => {
          if (!batchDownloadDir.trim()) {
            message.warning("请输入本地保存目录路径");
            return;
          }
          setBatchDownloadOpen(false);
          await startBatchDownloadToDir(batchDownloadDir);
        }}
      >
        <div style={{ fontSize: 12, color: "var(--text-muted, #64748b)", marginBottom: 8 }}>
          输入本地目标目录完整路径，所选文件将依次下载到该目录：
        </div>
        <Input
          value={batchDownloadDir}
          onChange={(e) => setBatchDownloadDir(e.target.value)}
          placeholder="D:\\downloads"
          onPressEnter={() => {
            if (batchDownloadDir.trim()) {
              setBatchDownloadOpen(false);
              void startBatchDownloadToDir(batchDownloadDir);
            }
          }}
        />
      </Modal>
    </div>
  );
}

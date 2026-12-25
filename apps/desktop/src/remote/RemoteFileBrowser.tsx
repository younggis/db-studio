import { useCallback, useEffect, useMemo, useState } from "react";
import { Button, Input, Modal, Space, Table, Tag, message } from "antd";
import {
  ArrowUp,
  Download,
  Edit3,
  FileText,
  Folder,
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

  const loadDir = useCallback(async (sid: string, dir: string) => {
    setLoading(true);
    try {
      const list = await remoteApi.fsList(sid, dir);
      setEntries(list);
      setCwd(dir);
      setPathInput(dir);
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
    const localPath = window.prompt("输入本地保存完整路径：", entry.name);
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
      className={`remote-fs-wrap ${dragOver ? "is-dragover" : ""}`}
      style={{ display: active ? "flex" : "none" }}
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
          icon={<Upload size={13} />}
          disabled={!fsSessionId}
          onClick={() => {
            const p = window.prompt("输入要上传的本地文件完整路径：");
            if (p) {
              const name = p.split(/[\\/]/).pop() || "upload.bin";
              void startUploadLocalPath(p, name);
            }
          }}
        >
          上传文件
        </Button>
        <Button
          size="small"
          icon={<FolderPlus size={13} />}
          disabled={!fsSessionId}
          onClick={() => {
            const dir = window.prompt("输入要上传的本地目录完整路径：");
            if (dir && fsSessionId) {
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
        <Button size="small" onClick={() => setShowHidden((v) => !v)}>
          {showHidden ? "隐藏点文件" : "显示隐藏"}
        </Button>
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

      <div className="remote-fs-table">
        <Table<RemoteEntry>
          rowKey="path"
          size="small"
          loading={loading}
          pagination={false}
          dataSource={displayed}
          onRow={(record) => ({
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
        open={Boolean(chmodTarget)}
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
    </div>
  );
}

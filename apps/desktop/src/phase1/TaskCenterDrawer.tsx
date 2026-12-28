import { Drawer, Progress, Tag, Button, Empty, Space, Tooltip, message } from "antd";
import {
  Activity, AlertTriangle, CheckCircle2, Copy, FolderOpen, RefreshCw, Square, Trash2, XCircle,
} from "lucide-react";
import {
  TASK_KIND_LABELS,
  TASK_STATUS_LABELS,
  useTaskCenter,
  type BackgroundTask,
  type TaskStatus,
} from "./task-center";
import { copyTextWithFallback } from "../crash-guard";

const STATUS_TAG_COLOR: Record<TaskStatus, string> = {
  queued: "default",
  running: "processing",
  waiting: "gold",
  paused: "default",
  succeeded: "success",
  failed: "error",
  cancelled: "warning",
  interrupted: "orange",
};

function formatTime(ts: number): string {
  const d = new Date(ts);
  return d.toLocaleTimeString("zh-CN", { hour12: false });
}

function parentDirectory(filePath: string): string {
  const idx = Math.max(filePath.lastIndexOf("\\"), filePath.lastIndexOf("/"));
  return idx > 0 ? filePath.slice(0, idx) : filePath;
}

export default function TaskCenterDrawer() {
  const open = useTaskCenter((s) => s.drawerOpen);
  const setOpen = useTaskCenter((s) => s.setDrawerOpen);
  const tasks = useTaskCenter((s) => s.tasks);
  const selectedId = useTaskCenter((s) => s.selectedTaskId);
  const selectTask = useTaskCenter((s) => s.selectTask);
  const cancelTask = useTaskCenter((s) => s.cancelTask);
  const retryTask = useTaskCenter((s) => s.retryTask);
  const clearFinished = useTaskCenter((s) => s.clearFinished);

  const selected: BackgroundTask | undefined =
    tasks.find((t) => t.id === selectedId) ?? tasks[0];

  const runningCount = tasks.filter((t) => t.status === "running" || t.status === "queued").length;
  const failedCount = tasks.filter((t) => t.status === "failed" || t.status === "interrupted").length;

  async function handleCopyPath(path: string) {
    await copyTextWithFallback(path);
    message.success("已复制路径");
  }

  async function handleOpenDir(path: string) {
    const dir = parentDirectory(path);
    try {
      const api = window.dbStudio as unknown as {
        files?: { revealPath?: (p: string) => Promise<void>; openDirectory?: (p: string) => Promise<void> };
      };
      if (api?.files?.revealPath) {
        await api.files.revealPath(path);
        return;
      }
      if (api?.files?.openDirectory) {
        await api.files.openDirectory(dir);
        return;
      }
    } catch {
      // fallback to clipboard
    }
    await copyTextWithFallback(dir);
    message.info(`已复制输出目录路径：${dir}`);
  }

  return (
    <Drawer
      title={
        <div className="p1-tc-header">
          <Activity size={16} />
          <span>后台任务中心</span>
          <Tag color={runningCount > 0 ? "processing" : "default"}>运行中 {runningCount}</Tag>
          {failedCount > 0 && <Tag color="error">异常/中断 {failedCount}</Tag>}
        </div>
      }
      open={open}
      onClose={() => setOpen(false)}
      width={680}
      extra={
        <Button size="small" icon={<Trash2 size={13} />} onClick={clearFinished}>
          清理已结束
        </Button>
      }
    >
      {tasks.length === 0 ? (
        <Empty description="暂无后台任务（查询导出、GIS 导入/导出、迁移、备份、文件传输会在此统一追踪）" />
      ) : (
        <div className="p1-tc-layout">
          <div className="p1-tc-list">
            {tasks.map((task) => {
              const active = selected?.id === task.id;
              return (
                <div
                  key={task.id}
                  role="button"
                  tabIndex={0}
                  className={`p1-tc-card${active ? " is-active" : ""}`}
                  onClick={() => selectTask(task.id)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") selectTask(task.id);
                  }}
                >
                  <div className="p1-tc-card-top">
                    <span className="p1-tc-card-title">{task.title}</span>
                    <Tag color={STATUS_TAG_COLOR[task.status]}>{TASK_STATUS_LABELS[task.status]}</Tag>
                  </div>
                  <div className="p1-tc-card-meta">
                    <span>{TASK_KIND_LABELS[task.kind]}</span>
                    {task.isWriteTask && <Tag color="gold">写入任务</Tag>}
                    <span>{formatTime(task.updatedAt)}</span>
                  </div>
                  {task.status === "running" && (
                    <Progress percent={task.progress ?? 0} size="small" status="active" />
                  )}
                  {task.detail && <div className="p1-tc-card-detail">{task.detail}</div>}
                </div>
              );
            })}
          </div>

          {selected && (
            <div className="p1-tc-detail">
              <div className="p1-tc-detail-head">
                <div>
                  <div className="p1-tc-detail-title">{selected.title}</div>
                  <div className="p1-tc-detail-sub">
                    {TASK_KIND_LABELS[selected.kind]} · 创建于 {formatTime(selected.createdAt)}
                  </div>
                </div>
                <Space>
                  {(selected.status === "running" || selected.status === "queued") && (
                    <Button size="small" danger icon={<Square size={12} />} onClick={() => void cancelTask(selected.id)}>
                      取消任务
                    </Button>
                  )}
                  {selected.canRetry && !selected.isWriteTask && selected.status === "failed" && (
                    <Button size="small" icon={<RefreshCw size={12} />} onClick={() => void retryTask(selected.id)}>
                      重试
                    </Button>
                  )}
                </Space>
              </div>

              {selected.status === "interrupted" && selected.isWriteTask && (
                <div className="p1-tc-warn-box">
                  <AlertTriangle size={14} />
                  <span>该写入任务因应用重启中断，已禁止自动重试。请先核查目标表/文件后再决定是否重新发起。</span>
                </div>
              )}

              {selected.artifacts.length > 0 && (
                <div className="p1-tc-section">
                  <div className="p1-tc-section-title">输出产物</div>
                  {selected.artifacts.map((art) => (
                    <div key={art.path} className="p1-tc-artifact">
                      <span className="p1-tc-artifact-path" title={art.path}>
                        <strong>{art.label}：</strong>{art.path}
                      </span>
                      <Space size={4}>
                        <Tooltip title="打开输出目录">
                          <Button size="small" icon={<FolderOpen size={12} />} onClick={() => void handleOpenDir(art.path)} />
                        </Tooltip>
                        <Tooltip title="复制路径">
                          <Button size="small" icon={<Copy size={12} />} onClick={() => void handleCopyPath(art.path)} />
                        </Tooltip>
                      </Space>
                    </div>
                  ))}
                </div>
              )}

              <div className="p1-tc-section">
                <div className="p1-tc-section-title">
                  <span>脱敏任务日志 ({selected.logs.length})</span>
                  {selected.error && (
                    <Button
                      size="small"
                      type="link"
                      icon={<Copy size={12} />}
                      onClick={async () => {
                        await copyTextWithFallback(selected.error!);
                        message.success("已复制脱敏错误详情");
                      }}
                    >
                      复制脱敏详情
                    </Button>
                  )}
                </div>
                <div className="p1-tc-logs">
                  {selected.logs.map((entry, idx) => (
                    <div key={`${entry.at}-${idx}`} className={`p1-tc-log is-${entry.level}`}>
                      <span className="p1-tc-log-time">[{formatTime(entry.at)}]</span>
                      <span className="p1-tc-log-msg">{entry.message}</span>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          )}
        </div>
      )}
    </Drawer>
  );
}

export function TaskCenterStatusBadge() {
  const tasks = useTaskCenter((s) => s.tasks);
  const setOpen = useTaskCenter((s) => s.setDrawerOpen);
  const running = tasks.filter((t) => t.status === "running" || t.status === "queued").length;
  const failed = tasks.filter((t) => t.status === "failed" || t.status === "interrupted").length;

  return (
    <button
      type="button"
      className={`p1-tc-status-pill${running > 0 ? " is-running" : ""}${failed > 0 ? " is-failed" : ""}`}
      title="打开统一后台任务中心"
      onClick={() => setOpen(true)}
    >
      {running > 0 ? (
        <Activity size={13} />
      ) : failed > 0 ? (
        <XCircle size={13} />
      ) : (
        <CheckCircle2 size={13} />
      )}
      <span>
        任务{running > 0 ? ` 运行 ${running}` : ""}{failed > 0 ? ` 异常 ${failed}` : running === 0 && failed === 0 ? ` ${tasks.length}` : ""}
      </span>
    </button>
  );
}

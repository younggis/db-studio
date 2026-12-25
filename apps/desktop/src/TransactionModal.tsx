import { useState } from "react";
import { Alert, Button, Input, Modal, Space, Tag, message } from "antd";
import { CheckCircle2, PlayCircle, RotateCcw, Save } from "lucide-react";
import type { DatabaseEngine } from "@db-studio/shared";

interface TransactionModalProps {
  open: boolean;
  connectionId?: string;
  connectionName?: string;
  engine?: DatabaseEngine;
  onClose: () => void;
}

export default function TransactionModal({ open, connectionId, connectionName, engine, onClose }: TransactionModalProps) {
  const [savepoint, setSavepoint] = useState("sp_1");
  const [busy, setBusy] = useState(false);
  const [history, setHistory] = useState<Array<{ time: string; sql: string; status: "ok" | "error"; note?: string }>>([]);

  const runTx = async (sql: string, confirmDanger?: boolean) => {
    if (!connectionId) return;
    const execute = async () => {
      setBusy(true);
      try {
        await window.dbStudio.database.query(connectionId, sql);
        setHistory((prev) => [{ time: new Date().toLocaleTimeString(), sql, status: "ok" }, ...prev.slice(0, 19)]);
        message.success(`已执行：${sql}`);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        setHistory((prev) => [{ time: new Date().toLocaleTimeString(), sql, status: "error", note: msg }, ...prev.slice(0, 19)]);
        message.error(msg);
      } finally {
        setBusy(false);
      }
    };

    if (confirmDanger) {
      Modal.confirm({
        title: "确认执行事务控制语句",
        content: `将在「${connectionName ?? connectionId}」上执行：${sql}`,
        okText: "确认执行",
        cancelText: "取消",
        onOk: execute,
      });
    } else {
      await execute();
    }
  };

  return (
    <Modal
      open={open}
      onCancel={onClose}
      width={620}
      title={
        <Space size={8}>
          <PlayCircle size={16} />
          <span>手动事务控制{connectionName ? ` · ${connectionName}` : ""}</span>
        </Space>
      }
      footer={[
        <Button key="close" type="primary" onClick={onClose}>
          关闭
        </Button>,
      ]}
    >
      {!connectionId ? (
        <Alert type="info" showIcon message="请先选择一个数据库连接。" />
      ) : (
        <Space direction="vertical" style={{ width: "100%" }} size={12}>
          <Alert
            type="warning"
            showIcon
            message={`当前引擎：${engine ?? "-"}。注意：Web 端查询通过连接池/单次 IPC 调用，部分驱动仅在会话级连接有效时维持长事务；生产库请谨慎操作。`}
          />
          <Space wrap>
            <Button icon={<PlayCircle size={14} />} loading={busy} onClick={() => void runTx("BEGIN;")}>
              开启事务 (BEGIN)
            </Button>
            <Button type="primary" icon={<CheckCircle2 size={14} />} loading={busy} onClick={() => void runTx("COMMIT;", true)}>
              提交 (COMMIT)
            </Button>
            <Button danger icon={<RotateCcw size={14} />} loading={busy} onClick={() => void runTx("ROLLBACK;", true)}>
              回滚 (ROLLBACK)
            </Button>
          </Space>
          <Space wrap>
            <Input
              style={{ width: 180 }}
              value={savepoint}
              onChange={(e: any) => setSavepoint(e.target.value)}
              placeholder="保存点名称"
            />
            <Button
              icon={<Save size={14} />}
              disabled={!savepoint.trim()}
              loading={busy}
              onClick={() => void runTx(`SAVEPOINT ${savepoint.trim()};`)}
            >
              创建保存点
            </Button>
            <Button
              disabled={!savepoint.trim()}
              loading={busy}
              onClick={() => void runTx(`ROLLBACK TO SAVEPOINT ${savepoint.trim()};`, true)}
            >
              回滚至保存点
            </Button>
          </Space>

          <div
            style={{
              maxHeight: 220,
              overflow: "auto",
              border: "1px solid var(--wb-border, #cfd7d1)",
              borderRadius: 6,
              padding: 8,
              background: "var(--wb-bg-subtle, #fafbf9)",
            }}
          >
            {history.length === 0 ? (
              <div style={{ fontSize: 12, color: "var(--wb-text-muted, #66736a)" }}>尚无事务控制记录</div>
            ) : (
              history.map((h, i) => (
                <div key={i} style={{ fontSize: 12, marginBottom: 4, display: "flex", gap: 8, alignItems: "center" }}>
                  <span style={{ color: "var(--wb-text-muted, #66736a)" }}>{h.time}</span>
                  <Tag color={h.status === "ok" ? "green" : "red"}>{h.status === "ok" ? "成功" : "失败"}</Tag>
                  <code style={{ flex: 1 }}>{h.sql}</code>
                  {h.note && <span style={{ color: "#f53f3f" }}>{h.note}</span>}
                </div>
              ))
            )}
          </div>
        </Space>
      )}
    </Modal>
  );
}

import { useEffect, useMemo, useState } from "react";
import { Alert, Button, Checkbox, Input, Modal, Select, Space, Tag, message } from "antd";
import { Copy, Play, Shield } from "lucide-react";
import {
  buildGrantRevokeSql,
  getCommercialCapabilities,
  type DatabaseEngine,
  type TableInfo,
} from "@db-studio/shared";

interface RbacModalProps {
  open: boolean;
  connectionId?: string;
  connectionName?: string;
  engine?: DatabaseEngine;
  schemas: string[];
  onClose: () => void;
}

const PRIVILEGES = ["SELECT", "INSERT", "UPDATE", "DELETE", "REFERENCES", "TRIGGER", "TRUNCATE"];

export default function RbacModal({ open, connectionId, connectionName, engine, schemas, onClose }: RbacModalProps) {
  const [schema, setSchema] = useState<string>(schemas[0] ?? "");
  const [tables, setTables] = useState<TableInfo[]>([]);
  const [table, setTable] = useState<string>("");
  const [principal, setPrincipal] = useState("");
  const [grants, setGrants] = useState<string[]>(["SELECT"]);
  const [revokes, setRevokes] = useState<string[]>([]);
  const [executing, setExecuting] = useState(false);

  const caps = engine ? getCommercialCapabilities(engine) : undefined;
  const writable = caps?.rbacLevel === "full-sql-rbac";

  useEffect(() => {
    if (!schema && schemas.length > 0) setSchema(schemas[0]!);
  }, [schemas, schema]);

  useEffect(() => {
    if (!open || !connectionId || !writable) return;
    window.dbStudio.database
      .tables(connectionId, schema || undefined, { limit: 200 })
      .then((items) => {
        setTables(items);
        if (!table && items[0]?.name) setTable(items[0].name);
      })
      .catch(() => setTables([]));
  }, [open, connectionId, schema, writable]);

  const previewSql = useMemo(() => {
    if (!engine || !writable || !principal.trim() || !table.trim()) return "";
    try {
      return buildGrantRevokeSql(engine, {
        principal: principal.trim(),
        schema,
        table: table.trim(),
        grants,
        revokes,
      });
    } catch {
      return "";
    }
  }, [engine, writable, principal, schema, table, grants, revokes]);

  const copySql = async () => {
    if (!previewSql) return;
    await navigator.clipboard.writeText(previewSql);
    message.success("已复制 GRANT / REVOKE SQL");
  };

  const executeSql = () => {
    if (!connectionId || !previewSql) return;
    Modal.confirm({
      title: "确认执行权限变更",
      content: (
        <div>
          <p style={{ marginBottom: 8 }}>将在「{connectionName ?? connectionId}」上执行以下 SQL：</p>
          <pre style={{ margin: 0, padding: 8, background: "var(--wb-bg-subtle, #fafbf9)", borderRadius: 6, fontSize: 12 }}>
            {previewSql}
          </pre>
        </div>
      ),
      okText: "确认执行",
      okType: "danger",
      cancelText: "取消",
      onOk: async () => {
        setExecuting(true);
        try {
          await window.dbStudio.database.query(connectionId, previewSql);
          message.success("权限变更已执行");
        } catch (err) {
          message.error(err instanceof Error ? err.message : String(err));
        } finally {
          setExecuting(false);
        }
      },
    });
  };

  return (
    <Modal
      open={open}
      onCancel={onClose}
      width={680}
      title={
        <Space size={8}>
          <Shield size={16} />
          <span>RBAC 权限矩阵{connectionName ? ` · ${connectionName}` : ""}</span>
        </Space>
      }
      footer={[
        <Button key="copy" icon={<Copy size={14} />} disabled={!previewSql} onClick={() => void copySql()}>
          复制 SQL
        </Button>,
        <Button key="run" type="primary" danger icon={<Play size={14} />} disabled={!previewSql || !writable} loading={executing} onClick={executeSql}>
          执行变更
        </Button>,
        <Button key="close" onClick={onClose}>
          关闭
        </Button>,
      ]}
    >
      {!connectionId || !engine ? (
        <Alert type="info" showIcon message="请先选择一个数据库连接。" />
      ) : !writable ? (
        <Alert
          type="warning"
          showIcon
          message={`当前引擎（${engine}）RBAC 级别为：${caps?.rbacLevel ?? "none"}，不支持标准 SQL GRANT/REVOKE 变更。`}
        />
      ) : (
        <Space direction="vertical" style={{ width: "100%" }} size={12}>
          <Space wrap>
            <Select
              style={{ width: 160 }}
              value={schema || undefined}
              placeholder="Schema"
              onChange={(v: string) => setSchema(v)}
              options={schemas.map((s) => ({ value: s, label: s }))}
            />
            <Select
              showSearch
              style={{ width: 220 }}
              value={table || undefined}
              placeholder="选择表"
              onChange={(v: string) => setTable(v)}
              options={tables.map((t) => ({ value: t.name, label: t.name }))}
            />
            <Input
              style={{ width: 220 }}
              value={principal}
              onChange={(e: any) => setPrincipal(e.target.value)}
              placeholder="角色 / 用户名（如 app_reader）"
            />
          </Space>

          <div>
            <div style={{ marginBottom: 6, fontWeight: 600 }}>
              <Tag color="green">GRANT 授予</Tag>
            </div>
            <Checkbox.Group
              options={PRIVILEGES}
              value={grants}
              onChange={(vals: any) => setGrants(vals as string[])}
            />
          </div>

          <div>
            <div style={{ marginBottom: 6, fontWeight: 600 }}>
              <Tag color="red">REVOKE 回收</Tag>
            </div>
            <Checkbox.Group
              options={PRIVILEGES}
              value={revokes}
              onChange={(vals: any) => setRevokes(vals as string[])}
            />
          </div>

          <div>
            <div style={{ marginBottom: 6, fontSize: 12, color: "var(--wb-text-muted, #66736a)" }}>SQL 预览（需二次确认后执行）：</div>
            <pre
              style={{
                minHeight: 72,
                margin: 0,
                padding: 10,
                borderRadius: 6,
                border: "1px solid var(--wb-border, #cfd7d1)",
                background: "var(--wb-bg-subtle, #fafbf9)",
                fontFamily: "var(--wb-font-mono, monospace)",
                fontSize: 12,
                whiteSpace: "pre-wrap",
              }}
            >
              {previewSql || "-- 请填写角色/用户名、选择表并勾选授予或回收权限"}
            </pre>
          </div>
        </Space>
      )}
    </Modal>
  );
}

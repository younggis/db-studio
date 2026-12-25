import { useCallback, useEffect, useState } from "react";
import { Alert, Button, Empty, Modal, Space, Table, Tabs, message } from "antd";
import { Blocks, RefreshCw } from "lucide-react";
import type { DatabaseEngine, QueryResult } from "@db-studio/shared";

interface ExtendedObjectsModalProps {
  open: boolean;
  connectionId?: string;
  connectionName?: string;
  engine?: DatabaseEngine;
  onClose: () => void;
}

interface ObjectTabSpec {
  key: string;
  label: string;
  sql: string;
}

function getTabsForEngine(engine?: DatabaseEngine): ObjectTabSpec[] {
  if (!engine) return [];
  if (engine === "postgres" || engine === "kingbase" || engine === "opengauss" || engine === "greenplum") {
    return [
      { key: "extensions", label: "扩展 (Extensions)", sql: "SELECT extname AS name, extversion AS version, extrelocatable AS relocatable FROM pg_extension ORDER BY extname LIMIT 200" },
      { key: "triggers", label: "触发器 (Triggers)", sql: "SELECT trigger_schema AS schema_name, event_object_table AS table_name, trigger_name, event_manipulation AS event, action_timing AS timing FROM information_schema.triggers ORDER BY trigger_name LIMIT 200" },
      { key: "sequences", label: "序列 (Sequences)", sql: "SELECT sequence_schema AS schema_name, sequence_name, data_type, start_value, increment FROM information_schema.sequences ORDER BY sequence_name LIMIT 200" },
      { key: "types", label: "自定义类型 (Types)", sql: "SELECT n.nspname AS schema_name, t.typname AS type_name, t.typtype AS kind FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname NOT IN ('pg_catalog','information_schema') AND t.typtype IN ('e','c','d') ORDER BY t.typname LIMIT 200" },
    ];
  }
  if (engine === "mysql" || engine === "mariadb" || engine === "oceanbase" || engine === "tidb") {
    return [
      { key: "triggers", label: "触发器 (Triggers)", sql: "SELECT TRIGGER_SCHEMA AS schema_name, EVENT_OBJECT_TABLE AS table_name, TRIGGER_NAME AS name, EVENT_MANIPULATION AS event, ACTION_TIMING AS timing FROM information_schema.TRIGGERS LIMIT 200" },
      { key: "events", label: "定时事件 (Events)", sql: "SELECT EVENT_SCHEMA AS schema_name, EVENT_NAME AS name, STATUS AS status, INTERVAL_VALUE AS interval_val FROM information_schema.EVENTS LIMIT 200" },
      { key: "routines", label: "存储过程/函数", sql: "SELECT ROUTINE_SCHEMA AS schema_name, ROUTINE_NAME AS name, ROUTINE_TYPE AS type FROM information_schema.ROUTINES LIMIT 200" },
    ];
  }
  if (engine === "sqlite") {
    return [
      { key: "triggers", label: "触发器 (Triggers)", sql: "SELECT name, tbl_name AS table_name, sql FROM sqlite_master WHERE type = 'trigger' ORDER BY name LIMIT 200" },
      { key: "indexes", label: "索引 (Indexes)", sql: "SELECT name, tbl_name AS table_name, sql FROM sqlite_master WHERE type = 'index' ORDER BY name LIMIT 200" },
    ];
  }
  return [];
}

export default function ExtendedObjectsModal({ open, connectionId, connectionName, engine, onClose }: ExtendedObjectsModalProps) {
  const specs = getTabsForEngine(engine);
  const [activeKey, setActiveKey] = useState<string>(specs[0]?.key ?? "");
  const [loading, setLoading] = useState(false);
  const [result, setResult] = useState<QueryResult | null>(null);
  const [error, setError] = useState<string>();

  useEffect(() => {
    if (specs.length > 0 && !specs.some((s) => s.key === activeKey)) {
      setActiveKey(specs[0]!.key);
    }
  }, [engine]);

  const loadTab = useCallback(async (key: string) => {
    const spec = specs.find((s) => s.key === key);
    if (!connectionId || !spec) return;
    setLoading(true);
    setError(undefined);
    try {
      const res = await window.dbStudio.database.query(connectionId, spec.sql, [], undefined, { preview: true });
      setResult(res);
    } catch (err) {
      setResult(null);
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [connectionId, engine, activeKey]);

  useEffect(() => {
    if (open && connectionId && activeKey) void loadTab(activeKey);
  }, [open, connectionId, activeKey]);

  const columns = (result?.columns ?? []).map((col) => ({
    title: col,
    dataIndex: col,
    key: col,
    ellipsis: true,
    render: (value: unknown) => (value === null || value === undefined ? "" : String(value)),
  }));

  const dataSource = (result?.rows ?? []).map((row, idx) => ({ key: String(idx), ...row }));

  return (
    <Modal
      open={open}
      onCancel={onClose}
      width={880}
      title={
        <Space size={8}>
          <Blocks size={16} />
          <span>扩展对象浏览器{connectionName ? ` · ${connectionName}` : ""}</span>
        </Space>
      }
      footer={[
        <Button key="refresh" icon={<RefreshCw size={14} />} loading={loading} onClick={() => void loadTab(activeKey)}>
          刷新
        </Button>,
        <Button key="close" type="primary" onClick={onClose}>
          关闭
        </Button>,
      ]}
    >
      {!connectionId || specs.length === 0 ? (
        <Alert type="info" showIcon message={`当前引擎（${engine ?? "未选择"}）暂不支持扩展对象清单查询。`} />
      ) : (
        <>
          <Tabs
            activeKey={activeKey}
            onChange={(k: string) => {
              setActiveKey(k);
              void loadTab(k);
            }}
            items={specs.map((s) => ({ key: s.key, label: s.label }))}
          />
          {error && <Alert type="error" showIcon message={error} style={{ marginBottom: 10 }} />}
          <Table
            size="small"
            loading={loading}
            columns={columns}
            dataSource={dataSource}
            scroll={{ x: "max-content", y: 380 }}
            pagination={{ pageSize: 20, showSizeChanger: false }}
            locale={{ emptyText: <Empty description="暂无扩展对象" /> }}
          />
        </>
      )}
    </Modal>
  );
}

import { useEffect, useMemo, useState } from "react";
import { Alert, Button, Checkbox, Input, Modal, Select, Spin } from "antd";
import type { ColumnInfo, DatabaseEngine, TableInfo } from "@db-studio/shared";
import { buildSelectQuery } from "./query-builder";

type Props = {
  open: boolean;
  connectionId: string;
  engine: DatabaseEngine;
  schema: string;
  tables: TableInfo[];
  onCancel: () => void;
  onApply: (sql: string) => void;
};

export default function QueryBuilderModal({ open, connectionId, engine, schema, tables, onCancel, onApply }: Props) {
  const [tableName, setTableName] = useState("");
  const [columns, setColumns] = useState<ColumnInfo[]>([]);
  const [selectedColumns, setSelectedColumns] = useState<string[]>([]);
  const [where, setWhere] = useState("");
  const [orderBy, setOrderBy] = useState("");
  const [orderDirection, setOrderDirection] = useState<"ASC" | "DESC">("ASC");
  const [limit, setLimit] = useState("100");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  const tableOptions = useMemo(() => tables.map((table) => ({
    value: table.name,
    label: table.type === "view" ? `${table.name} · 视图` : table.name,
  })), [tables]);

  useEffect(() => {
    if (!open) return;
    setWhere("");
    setOrderBy("");
    setOrderDirection("ASC");
    setLimit("100");
    setError("");
    setTableName((current) => tables.some((table) => table.name === current) ? current : tables[0]?.name ?? "");
  }, [open, tables]);

  useEffect(() => {
    if (!open || !connectionId || !tableName) {
      setColumns([]);
      setSelectedColumns([]);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setError("");
    void window.dbStudio.database.columns(connectionId, tableName, schema).then((nextColumns) => {
      if (cancelled) return;
      setColumns(nextColumns);
      setSelectedColumns(nextColumns.map((column) => column.name));
      setOrderBy("");
    }).catch((cause) => {
      if (cancelled) return;
      setColumns([]);
      setSelectedColumns([]);
      setError(cause instanceof Error ? cause.message : String(cause));
    }).finally(() => { if (!cancelled) setLoading(false); });
    return () => { cancelled = true; };
  }, [open, connectionId, schema, tableName]);

  function apply() {
    try {
      const parsedLimit = limit.trim() ? Number(limit) : undefined;
      onApply(buildSelectQuery({
        engine, schema, table: tableName, columns: selectedColumns, where, orderBy, orderDirection,
        limit: parsedLimit,
      }));
      onCancel();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }

  return (
    <Modal
      title="查询构建器"
      open={open}
      onCancel={onCancel}
      width={680}
      className="wb-surface query-builder-modal"
      footer={[
        <Button key="cancel" onClick={onCancel}>取消</Button>,
        <Button key="apply" type="primary" onClick={apply} disabled={loading || !tableName}>生成到 SQL 编辑器</Button>,
      ]}
    >
      <div className="query-builder-form">
        <Alert type="info" showIcon message="生成可编辑的 SELECT 草稿，不会自动执行。过滤条件按当前数据库方言填写。" />
        <label>表 / 视图</label>
        <Select aria-label="查询构建器数据表" value={tableName || undefined} options={tableOptions}
          placeholder="当前 Schema 没有可用表" onChange={setTableName} showSearch optionFilterProp="label" />
        <label>字段</label>
        <div className="query-builder-columns" aria-label="查询构建器字段">
          {loading ? <Spin size="small" /> : columns.map((column) => (
            <Checkbox key={column.name} checked={selectedColumns.includes(column.name)}
              onChange={(event) => setSelectedColumns((current) => event.target.checked
                ? [...current, column.name]
                : current.filter((name) => name !== column.name))}>
              <span>{column.name}</span><span className="query-builder-type">{column.dataType}</span>
            </Checkbox>
          ))}
          {!loading && columns.length === 0 && <span className="query-builder-empty">选择数据表后加载字段</span>}
        </div>
        <label htmlFor="query-builder-where">过滤条件</label>
        <Input.TextArea id="query-builder-where" aria-label="过滤条件" rows={3} value={where}
          onChange={(event) => setWhere(event.target.value)} placeholder="例如 status = 'active'；请勿输入 WHERE" />
        <div className="query-builder-order">
          <div><label>排序字段</label><Select aria-label="排序字段" allowClear value={orderBy || undefined}
            options={columns.map((column) => ({ value: column.name, label: column.name }))}
            placeholder="不排序" onChange={(value) => setOrderBy(value ?? "")} /></div>
          <div><label>顺序</label><Select aria-label="排序顺序" value={orderDirection} onChange={setOrderDirection}
            options={[{ value: "ASC", label: "升序" }, { value: "DESC", label: "降序" }]} /></div>
          <div><label>最大行数</label><Input aria-label="最大行数" type="number" min={1} step={1} value={limit}
            onChange={(event) => setLimit(event.target.value)} /></div>
        </div>
        {error && <Alert type="error" showIcon message={error} />}
      </div>
    </Modal>
  );
}

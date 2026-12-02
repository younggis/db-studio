import { useEffect, useMemo, useState } from "react";
import { Alert, Button, Input, Modal, Select, Spin } from "antd";
import type { ColumnInfo, TableInfo } from "@db-studio/shared";
import { buildPostgisProcessingSql, type PostgisProcessingOperation } from "./postgis-processing";

type Props = {
  open: boolean;
  connectionId: string;
  schema: string;
  table: string;
  tables: TableInfo[];
  onCancel: () => void;
  onGenerate: (sql: string) => void;
};

const operations: Array<{ value: PostgisProcessingOperation; label: string; parameter?: string; helper: string }> = [
  { value: "buffer", label: "缓冲区", parameter: "缓冲距离", helper: "几何字段使用当前 SRID 的坐标单位；geography 字段以米计。" },
  { value: "clip", label: "裁剪", helper: "叠加图层需使用兼容坐标系；结果保留与叠加图层相交的几何部分。" },
  { value: "dissolve", label: "融合", helper: "可按属性分组；不选分组字段时融合整张图层。" },
  { value: "merge", label: "合并图层", helper: "保留两层同名且类型一致的普通字段，并统一输出几何列。" },
  { value: "polygonize", label: "线转面", helper: "输入线段需要正确节点化；输出为 polygonize 几何集合。" },
  { value: "simplify", label: "拓扑保留简化", parameter: "简化容差", helper: "容差使用几何字段坐标系单位。" },
  { value: "centroid", label: "质心", helper: "为每条记录生成质心几何。" },
  { value: "transform", label: "重投影", parameter: "目标 SRID", helper: "例如 3857；输出使用目标坐标系。" },
  { value: "validate", label: "几何有效性检查", helper: "只返回无效几何与有效性原因，并包含空几何记录。" },
  { value: "make-valid", label: "修复几何", helper: "用 ST_MakeValid 生成修复结果；几何类型可能发生变化。" },
];

const isSpatialColumn = (column: ColumnInfo) => /^(geometry|geography)$/i.test(column.dataType.trim());

export default function PostgisProcessingModal({ open, connectionId, schema, table, tables, onCancel, onGenerate }: Props) {
  const [columns, setColumns] = useState<ColumnInfo[]>([]);
  const [geometryColumn, setGeometryColumn] = useState("");
  const [operation, setOperation] = useState<PostgisProcessingOperation>("buffer");
  const [parameter, setParameter] = useState("100");
  const [groupBy, setGroupBy] = useState("");
  const [secondaryTable, setSecondaryTable] = useState("");
  const [secondaryColumns, setSecondaryColumns] = useState<ColumnInfo[]>([]);
  const [secondaryGeometryColumn, setSecondaryGeometryColumn] = useState("");
  const [outputColumn, setOutputColumn] = useState("result_geom");
  const [loading, setLoading] = useState(false);
  const [secondaryLoading, setSecondaryLoading] = useState(false);
  const [error, setError] = useState("");

  const geometryColumns = useMemo(() => columns.filter(isSpatialColumn), [columns]);
  const secondaryGeometryColumns = useMemo(() => secondaryColumns.filter(isSpatialColumn), [secondaryColumns]);
  const secondaryTables = useMemo(() => tables.filter((item) => item.name !== table), [tables, table]);
  const needsSecondary = operation === "clip" || operation === "merge";
  const currentOperation = operations.find((item) => item.value === operation)!;
  const geometryColumnType = geometryColumns.find((column) => column.name === geometryColumn)?.dataType.toLowerCase();

  useEffect(() => {
    if (!open || !connectionId) return;
    let cancelled = false;
    setOperation("buffer");
    setParameter("100");
    setGroupBy("");
    setSecondaryTable("");
    setSecondaryColumns([]);
    setSecondaryGeometryColumn("");
    setError("");
    setLoading(true);
    void window.dbStudio.database.columns(connectionId, table, schema).then((nextColumns) => {
      if (cancelled) return;
      const spatial = nextColumns.filter(isSpatialColumn);
      setColumns(nextColumns);
      setGeometryColumn(spatial[0]?.name ?? "");
      setOutputColumn("result_geom");
    }).catch((cause) => {
      if (!cancelled) setError(cause instanceof Error ? cause.message : String(cause));
    }).finally(() => { if (!cancelled) setLoading(false); });
    return () => { cancelled = true; };
  }, [open, connectionId, schema, table]);

  useEffect(() => {
    if (!open || !needsSecondary) return;
    setSecondaryTable((current) => secondaryTables.some((item) => item.name === current)
      ? current : secondaryTables[0]?.name ?? "");
  }, [open, needsSecondary, secondaryTables]);

  useEffect(() => {
    if (!open || !needsSecondary || !connectionId || !secondaryTable) {
      setSecondaryColumns([]);
      setSecondaryGeometryColumn("");
      return;
    }
    let cancelled = false;
    setSecondaryLoading(true);
    setError("");
    void window.dbStudio.database.columns(connectionId, secondaryTable, schema).then((nextColumns) => {
      if (cancelled) return;
      const spatial = nextColumns.filter(isSpatialColumn);
      setSecondaryColumns(nextColumns);
      setSecondaryGeometryColumn(spatial[0]?.name ?? "");
    }).catch((cause) => {
      if (!cancelled) {
        setSecondaryColumns([]);
        setSecondaryGeometryColumn("");
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    }).finally(() => { if (!cancelled) setSecondaryLoading(false); });
    return () => { cancelled = true; };
  }, [open, needsSecondary, connectionId, schema, secondaryTable]);

  function generate() {
    try {
      const peerTable = tables.find((item) => item.name === secondaryTable);
      const peerColumn = secondaryGeometryColumns.find((column) => column.name === secondaryGeometryColumn);
      const peer = peerTable && peerColumn ? {
        schema: peerTable.schema || schema,
        table: peerTable.name,
        geometryColumn: peerColumn.name,
        geography: peerColumn.dataType.toLowerCase() === "geography",
        columns: secondaryColumns.map(({ name, dataType }) => ({ name, dataType })),
      } : undefined;
      const value = currentOperation.parameter ? Number(parameter) : undefined;
      const sql = buildPostgisProcessingSql({
        schema, table, geometryColumn, outputColumn: outputColumn.trim(), operation, value, groupBy,
        geography: geometryColumnType === "geography",
        columns: columns.map(({ name, dataType }) => ({ name, dataType })),
        overlay: operation === "clip" ? peer : undefined,
        secondary: operation === "merge" ? peer : undefined,
      });
      onGenerate(sql);
      onCancel();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }

  const outputRequired = operation !== "validate";
  const canGenerate = !loading && !secondaryLoading && !!geometryColumn
    && (!needsSecondary || (!!secondaryTable && !!secondaryGeometryColumn))
    && (!outputRequired || !!outputColumn.trim());

  return (
    <Modal
      title={`空间处理 · ${table}`}
      open={open}
      onCancel={onCancel}
      width={580}
      className="wb-surface postgis-processing-modal"
      footer={[
        <Button key="cancel" onClick={onCancel}>取消</Button>,
        <Button key="generate" type="primary" onClick={generate} disabled={!canGenerate}>生成 SQL 草稿</Button>,
      ]}
    >
      <div className="postgis-processing-form">
        <Alert type="info" showIcon message="生成 PostGIS 空间处理查询草稿，不会自动执行；执行后可在空间结果面板预览或保存为命名图层。" />
        <label>空间字段</label>
        <Select aria-label="处理空间字段" value={geometryColumn || undefined}
          options={geometryColumns.map((column) => ({ value: column.name, label: `${column.name} · ${column.dataType}` }))}
          placeholder={loading ? "正在读取字段…" : "未检测到 geometry / geography 字段"}
          onChange={setGeometryColumn} />
        <label>处理算法</label>
        <Select aria-label="空间处理算法" value={operation} options={operations.map(({ value, label }) => ({ value, label }))}
          onChange={(value) => { setOperation(value); setError(""); }} />
        {needsSecondary && <>
          <label>{operation === "clip" ? "叠加图层" : "第二图层"}</label>
          <Select aria-label="处理第二图层" value={secondaryTable || undefined}
            options={secondaryTables.map((item) => ({ value: item.name, label: item.name }))}
            placeholder={secondaryTables.length ? "选择图层" : "当前 Schema 没有其他图层"}
            onChange={setSecondaryTable} />
          <label>第二图层空间字段</label>
          <Select aria-label="处理第二图层空间字段" value={secondaryGeometryColumn || undefined}
            options={secondaryGeometryColumns.map((column) => ({ value: column.name, label: `${column.name} · ${column.dataType}` }))}
            placeholder={secondaryLoading ? "正在读取字段…" : "未检测到 geometry / geography 字段"}
            onChange={setSecondaryGeometryColumn} />
        </>}
        {currentOperation.parameter && <>
          <label>{currentOperation.parameter}</label>
          <Input aria-label={currentOperation.parameter} type="number" value={parameter}
            onChange={(event) => setParameter(event.target.value)} />
        </>}
        {operation === "dissolve" && <>
          <label>融合分组字段（可选）</label>
          <Select aria-label="融合分组字段" allowClear value={groupBy || undefined}
            options={columns.filter((column) => !isSpatialColumn(column)).map((column) => ({ value: column.name, label: column.name }))}
            placeholder="全部要素融合" onChange={(value) => setGroupBy(value ?? "")} />
        </>}
        {outputRequired && <>
          <label>输出几何列</label>
          <Input aria-label="输出几何列" value={outputColumn} onChange={(event) => setOutputColumn(event.target.value)} />
        </>}
        <div className="postgis-processing-helper">
          {operation === "buffer" && geometryColumnType
            ? geometryColumnType === "geography" ? "geography 缓冲距离以米计。" : "geometry 缓冲距离使用当前 SRID 的坐标单位。"
            : currentOperation.helper}
        </div>
        {(loading || secondaryLoading) && <Spin size="small" />}
        {error && <Alert type="error" showIcon message={error} />}
      </div>
    </Modal>
  );
}

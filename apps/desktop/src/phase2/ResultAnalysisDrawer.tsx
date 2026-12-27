import { useMemo, useState } from "react";
import { Alert, Button, Drawer, Empty, Input, InputNumber, Select, Space, Table, Tabs, Tag, message } from "antd";
import { BarChart3, Copy, Download, FileSpreadsheet, GitCompareArrows, Play, Save, SlidersHorizontal, Upload } from "lucide-react";
import {
  diffReportToMarkdown,
  diffResultSnapshots,
  type PinnedResultSnapshot,
  type SnapshotDiffReport,
} from "./result-diff";
import { PROFILE_SCOPE_LABELS, profileColumn } from "./column-profile";
import {
  bindParameterizedSql,
  extractSqlParameters,
  loadParameterizedTemplates,
  saveParameterizedTemplate,
  type ParameterizedSqlTemplate,
  type SqlParamDefinition,
} from "./parameterized-sql";
import { joinLocalWithQueryResult, parseCsvToDataset, type LocalFileDataset } from "./local-file-query";
import { copyTextWithFallback } from "../crash-guard";
import type { DatabaseEngine, QueryResult } from "@db-studio/shared";

export interface ResultAnalysisDrawerProps {
  open: boolean;
  onClose: () => void;
  snapshots: PinnedResultSnapshot[];
  connectionId?: string;
  engine?: DatabaseEngine;
  activeSql?: string;
  onInsertSqlDraft?: (sql: string) => void;
}

export default function ResultAnalysisDrawer({
  open,
  onClose,
  snapshots,
  connectionId,
  engine = "postgres",
  activeSql = "",
  onInsertSqlDraft,
}: ResultAnalysisDrawerProps) {
  const [beforeId, setBeforeId] = useState<string | undefined>(snapshots[0]?.resultId);
  const [afterId, setAfterId] = useState<string | undefined>(snapshots[1]?.resultId);
  const [keyColumns, setKeyColumns] = useState<string[]>([]);
  const [ignoredColumns, setIgnoredColumns] = useState<string[]>([]);
  const [floatTolerance, setFloatTolerance] = useState<number>(0);
  const [diffReport, setDiffReport] = useState<SnapshotDiffReport | null>(null);

  // B2 Profile state with live filter
  const [profileSnapshotId, setProfileSnapshotId] = useState<string | undefined>(snapshots[0]?.resultId);
  const [profileCol, setProfileCol] = useState<string | undefined>();
  const [profileFilterText, setProfileFilterText] = useState("");

  // B3 Parameterized SQL state
  const [paramSql, setParamSql] = useState(activeSql || "SELECT * FROM public.roads WHERE city = :city AND length_m >= :min_len");
  const paramNames = useMemo(() => extractSqlParameters(paramSql), [paramSql]);
  const [paramValues, setParamValues] = useState<Record<string, string>>({});
  const [paramExecBusy, setParamExecBusy] = useState(false);
  const [paramExecResult, setParamExecResult] = useState<QueryResult | null>(null);
  const [savedTemplates, setSavedTemplates] = useState<ParameterizedSqlTemplate[]>(() => loadParameterizedTemplates());

  // B4 Local file query & multi-source join state
  const [localFileName, setLocalFileName] = useState("local.csv");
  const [localCsvText, setLocalCsvText] = useState("");
  const [localFilterText, setLocalFilterText] = useState("");
  const [localDataset, setLocalDataset] = useState<LocalFileDataset | null>(null);
  const [leftJoinKey, setLeftJoinKey] = useState("");
  const [rightJoinKey, setRightJoinKey] = useState("");
  const [joinResult, setJoinResult] = useState<{ columns: string[]; rows: Record<string, unknown>[] } | null>(null);

  const beforeSnap = snapshots.find((s) => s.resultId === beforeId) ?? snapshots[0];
  const afterSnap = snapshots.find((s) => s.resultId === afterId) ?? snapshots[1];
  const commonCols = useMemo(() => {
    if (!beforeSnap || !afterSnap) return [];
    const afterSet = new Set(afterSnap.columns);
    return beforeSnap.columns.filter((c) => afterSet.has(c));
  }, [beforeSnap, afterSnap]);

  const profileSnap = snapshots.find((s) => s.resultId === profileSnapshotId) ?? snapshots[0];
  const activeProfileCol = profileCol && profileSnap?.columns.includes(profileCol)
    ? profileCol
    : profileSnap?.columns[0];

  // B2: Filter rows before profiling so denominator & histogram update synchronously
  const filteredProfileRows = useMemo(() => {
    if (!profileSnap) return [];
    const q = profileFilterText.trim().toLowerCase();
    if (!q) return profileSnap.rows;
    return profileSnap.rows.filter((row) =>
      Object.values(row).some((v) => v !== null && v !== undefined && String(v).toLowerCase().includes(q)),
    );
  }, [profileSnap, profileFilterText]);

  const colProfile = useMemo(() => {
    if (!profileSnap || !activeProfileCol) return null;
    return profileColumn(filteredProfileRows, activeProfileCol, {
      scope: profileSnap.truncated ? "sampled-preview" : "current-result",
    });
  }, [profileSnap, filteredProfileRows, activeProfileCol]);

  const filteredLocalRows = useMemo(() => {
    if (!localDataset) return [];
    const q = localFilterText.trim().toLowerCase();
    if (!q) return localDataset.rows;
    return localDataset.rows.filter((row) =>
      Object.values(row).some((v) => v !== null && v !== undefined && String(v).toLowerCase().includes(q)),
    );
  }, [localDataset, localFilterText]);

  function runDiff() {
    if (!beforeSnap || !afterSnap) {
      message.warning("请至少固定两个查询结果快照后再对比");
      return;
    }
    if (keyColumns.length === 0) {
      message.warning("请选择用于对比的主键或联合键列");
      return;
    }
    try {
      const report = diffResultSnapshots(beforeSnap, afterSnap, {
        keyColumns,
        ignoredColumns,
        floatTolerance,
      });
      setDiffReport(report);
    } catch (err) {
      message.error(err instanceof Error ? err.message : String(err));
    }
  }

  function buildBound() {
    const defs: SqlParamDefinition[] = paramNames.map((name) => ({
      name,
      type: "string",
      required: true,
    }));
    return bindParameterizedSql(paramSql, defs, paramValues, engine);
  }

  function runParamDraft() {
    try {
      const bound = buildBound();
      onInsertSqlDraft?.(bound.previewSql);
      message.success("已生成参数化 SQL 草稿（不会自动执行）");
    } catch (err) {
      message.warning(err instanceof Error ? err.message : String(err));
    }
  }

  async function runParamExecuteBound() {
    if (!connectionId) {
      message.warning("请先选择一个数据库连接后再执行绑定查询");
      return;
    }
    try {
      const bound = buildBound();
      setParamExecBusy(true);
      setParamExecResult(null);
      const res = await window.dbStudio.database.query(
        connectionId,
        bound.boundSql,
        bound.boundValues,
        `param-${Date.now()}`,
      );
      setParamExecResult(res);
      message.success(`驱动绑定执行成功：返回 ${res.rows.length} 行`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : String(err));
    } finally {
      setParamExecBusy(false);
    }
  }

  function handleSaveTemplate() {
    const tpl: ParameterizedSqlTemplate = {
      id: `tpl-${Date.now()}`,
      name: `参数模板 (${paramNames.join(", ") || "无参"})`,
      sql: paramSql,
      engine,
      params: paramNames.map((name) => ({ name, type: "string", required: true })),
      updatedAt: Date.now(),
    };
    const next = saveParameterizedTemplate(tpl);
    setSavedTemplates(next);
    message.success("已保存参数化模板（敏感参数值已自动剥离）");
  }

  function parseLocalText(name: string, text: string) {
    if (!text.trim()) {
      message.warning("请先拖入文件或粘贴 CSV/TSV/JSON 内容");
      return;
    }
    const lower = name.toLowerCase();
    if (lower.endsWith(".json") || lower.endsWith(".geojson")) {
      try {
        const parsed = JSON.parse(text);
        const arr: Record<string, unknown>[] = Array.isArray(parsed)
          ? parsed
          : Array.isArray(parsed?.features)
            ? parsed.features.map((f: { properties?: Record<string, unknown> }) => f.properties ?? {})
            : [];
        const cols = Array.from(new Set(arr.flatMap((r) => Object.keys(r))));
        const inferredTypes: Record<string, "string"> = {};
        cols.forEach((c) => { inferredTypes[c] = "string"; });
        setLocalDataset({
          name,
          format: lower.endsWith(".geojson") ? "geojson" : "json",
          columns: cols,
          inferredTypes,
          rows: arr,
          skippedRows: 0,
          encodingWarnings: [],
          truncatedByBudget: false,
        });
        setJoinResult(null);
        message.success(`已解析 ${name}：${arr.length} 行，${cols.length} 列`);
        return;
      } catch (err) {
        message.error(`JSON 解析失败：${err instanceof Error ? err.message : String(err)}`);
        return;
      }
    }
    const ds = parseCsvToDataset(name, text);
    setLocalDataset(ds);
    setJoinResult(null);
    message.success(`已解析 ${name}：${ds.rows.length} 行，${ds.columns.length} 列（跳过异常行 ${ds.skippedRows}）`);
  }

  async function handleFileDropOrPick(file: File) {
    setLocalFileName(file.name);
    if (file.name.toLowerCase().endsWith(".parquet")) {
      message.info(`已识别 Parquet 文件 ${file.name}：请使用 DuckDB 连接执行 SELECT * FROM read_parquet('${file.name}') 或导出 CSV 进行本地关联`);
      onInsertSqlDraft?.(`-- Parquet 本地查询草稿 (DuckDB)\nSELECT * FROM read_parquet('${file.name}') LIMIT 200;`);
      return;
    }
    const text = await file.text();
    setLocalCsvText(text);
    parseLocalText(file.name, text);
  }

  function runLocalJoin() {
    if (!beforeSnap || !localDataset || !leftJoinKey || !rightJoinKey) {
      message.warning("请先固定查询快照、加载本地文件并选择关联键列");
      return;
    }
    const joined = joinLocalWithQueryResult(beforeSnap.rows, beforeSnap.columns, {
      ...localDataset,
      rows: filteredLocalRows,
    }, {
      leftKey: leftJoinKey,
      rightKey: rightJoinKey,
      joinType: "left",
    });
    setJoinResult(joined);
  }

  async function handleExportLocalCsv() {
    const target = joinResult ?? (localDataset ? { columns: localDataset.columns, rows: filteredLocalRows } : null);
    if (!target) return;
    const header = target.columns.join(",");
    const body = target.rows.map((r) =>
      target.columns.map((c) => `"${String(r[c] ?? "").replaceAll('"', '""')}"`).join(","),
    );
    await copyTextWithFallback([header, ...body].join("\n"));
    message.success(`已导出并复制 CSV（${target.rows.length} 行）`);
  }

  return (
    <Drawer
      title="数据分析与复用（快照对比 · 画像 · 参数化 SQL · 本地关联）"
      open={open}
      onClose={onClose}
      width={820}
    >
      <Tabs
        items={[
          {
            key: "diff",
            label: <span><GitCompareArrows size={13} /> 结果快照对比 (B1)</span>,
            children: snapshots.length < 2 ? (
              <Empty description="请在查询结果工具栏点击「固定快照」至少固定两个快照后再按主键对比差异" />
            ) : (
              <Space direction="vertical" style={{ width: "100%" }} size={12}>
                <Space wrap>
                  <Select
                    style={{ width: 200 }}
                    value={beforeSnap?.resultId}
                    onChange={setBeforeId}
                    options={snapshots.map((s) => ({ value: s.resultId, label: `修复前：${s.label}` }))}
                  />
                  <Select
                    style={{ width: 200 }}
                    value={afterSnap?.resultId}
                    onChange={setAfterId}
                    options={snapshots.map((s) => ({ value: s.resultId, label: `修复后：${s.label}` }))}
                  />
                  <Select
                    mode="multiple"
                    style={{ minWidth: 200 }}
                    placeholder="选择主键/联合键列"
                    value={keyColumns}
                    onChange={setKeyColumns}
                    options={commonCols.map((c) => ({ value: c, label: c }))}
                  />
                  <Select
                    mode="multiple"
                    style={{ minWidth: 160 }}
                    placeholder="忽略对比列"
                    value={ignoredColumns}
                    onChange={setIgnoredColumns}
                    options={commonCols.map((c) => ({ value: c, label: c }))}
                  />
                  <InputNumber
                    min={0}
                    step={0.0001}
                    value={floatTolerance}
                    onChange={(v) => setFloatTolerance(v ?? 0)}
                    addonBefore="浮点容差"
                    style={{ width: 160 }}
                  />
                  <Button type="primary" onClick={runDiff}>开始对比</Button>
                </Space>

                {diffReport && (
                  <Space direction="vertical" style={{ width: "100%" }} size={10}>
                    {diffReport.truncationWarning && (
                      <Alert type="warning" showIcon message={diffReport.truncationWarning} />
                    )}
                    <Space wrap>
                      <Tag color="green">新增 {diffReport.added.length}</Tag>
                      <Tag color="red">删除 {diffReport.removed.length}</Tag>
                      <Tag color="blue">修改 {diffReport.modified.length}</Tag>
                      <Tag>未变 {diffReport.unchangedCount}</Tag>
                      {diffReport.anomalies.length > 0 && (
                        <Tag color="orange">空键/重复键异常 {diffReport.anomalies.length}</Tag>
                      )}
                      <Button
                        size="small"
                        icon={<Copy size={12} />}
                        onClick={async () => {
                          await copyTextWithFallback(diffReportToMarkdown(diffReport));
                          message.success("已复制 Markdown 差异报告");
                        }}
                      >
                        复制差异报告
                      </Button>
                    </Space>
                    <Table
                      size="small"
                      pagination={{ pageSize: 20 }}
                      rowKey="key"
                      dataSource={diffReport.modified}
                      columns={[
                        { title: "主键", dataIndex: "key", width: 180 },
                        {
                          title: "字段变化",
                          render: (_, rec) =>
                            rec.changes.map((ch) => (
                              <div key={ch.column}>
                                <strong>{ch.column}</strong>: {String(ch.before ?? "NULL")} → {String(ch.after ?? "NULL")}
                              </div>
                            )),
                        },
                      ]}
                    />
                  </Space>
                )}
              </Space>
            ),
          },
          {
            key: "profile",
            label: <span><BarChart3 size={13} /> 数据画像 (B2)</span>,
            children: !profileSnap ? (
              <Empty description="请在查询结果工具栏点击「固定快照」后再查看列画像与快速分布图" />
            ) : (
              <Space direction="vertical" style={{ width: "100%" }} size={12}>
                <Space wrap>
                  <Select
                    style={{ width: 220 }}
                    value={profileSnap.resultId}
                    onChange={setProfileSnapshotId}
                    options={snapshots.map((s) => ({ value: s.resultId, label: s.label }))}
                  />
                  <Select
                    style={{ width: 180 }}
                    value={activeProfileCol}
                    onChange={setProfileCol}
                    options={profileSnap.columns.map((c) => ({ value: c, label: c }))}
                  />
                  <Input
                    allowClear
                    style={{ width: 200 }}
                    placeholder="筛选行（同步更新统计分母）"
                    value={profileFilterText}
                    onChange={(e) => setProfileFilterText(e.target.value)}
                  />
                  {colProfile && (
                    <Tag color="processing">
                      {PROFILE_SCOPE_LABELS[colProfile.scope]} · 分母 {filteredProfileRows.length} / {profileSnap.rows.length} 行
                    </Tag>
                  )}
                </Space>
                {colProfile && (
                  <Space direction="vertical" style={{ width: "100%" }} size={8}>
                    <Space wrap>
                      <Tag>统计行数 {colProfile.totalRows}</Tag>
                      <Tag>非空 {colProfile.nonNullCount}</Tag>
                      <Tag color={colProfile.missingRate > 0 ? "orange" : "green"}>
                        缺失率 {(colProfile.missingRate * 100).toFixed(1)}%
                      </Tag>
                      <Tag>唯一值 {colProfile.distinctCount}</Tag>
                    </Space>
                    {colProfile.quantiles && (
                      <Space wrap>
                        <Tag>Min {colProfile.quantiles.min}</Tag>
                        <Tag>P25 {colProfile.quantiles.p25.toFixed(2)}</Tag>
                        <Tag>P50 {colProfile.quantiles.p50.toFixed(2)}</Tag>
                        <Tag>P75 {colProfile.quantiles.p75.toFixed(2)}</Tag>
                        <Tag>Max {colProfile.quantiles.max}</Tag>
                      </Space>
                    )}
                    {colProfile.histogram && colProfile.histogram.length > 0 && (
                      <div style={{ display: "flex", alignItems: "flex-end", gap: 4, height: 80, padding: "6px 0" }}>
                        {colProfile.histogram.map((bin) => {
                          const maxCnt = Math.max(1, ...colProfile.histogram!.map((b) => b.count));
                          const h = Math.max(4, Math.round((bin.count / maxCnt) * 68));
                          return (
                            <div key={bin.label} title={`${bin.label}: ${bin.count}`} style={{ flex: 1, display: "flex", flexDirection: "column", alignItems: "center" }}>
                              <div style={{ width: "100%", height: h, background: "#1677ff", borderRadius: 2 }} />
                            </div>
                          );
                        })}
                      </div>
                    )}
                    <Table
                      size="small"
                      pagination={false}
                      rowKey="value"
                      dataSource={colProfile.topValues}
                      columns={[
                        { title: "高频值", dataIndex: "value" },
                        { title: "频次", dataIndex: "count", width: 90 },
                        { title: "占比", dataIndex: "ratio", width: 90, render: (r: number) => `${(r * 100).toFixed(1)}%` },
                      ]}
                    />
                  </Space>
                )}
              </Space>
            ),
          },
          {
            key: "params",
            label: <span><SlidersHorizontal size={13} /> 参数化 SQL (B3)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                {savedTemplates.length > 0 && (
                  <Select
                    style={{ width: 280 }}
                    placeholder="加载已保存的参数模板"
                    onChange={(id) => {
                      const found = savedTemplates.find((t) => t.id === id);
                      if (found) setParamSql(found.sql);
                    }}
                    options={savedTemplates.map((t) => ({ value: t.id, label: t.name }))}
                  />
                )}
                <Input.TextArea
                  rows={4}
                  value={paramSql}
                  onChange={(e) => setParamSql(e.target.value)}
                  placeholder="支持 :param 与 {{param}} 语法（执行时通过驱动参数绑定传值）"
                />
                {paramNames.map((name) => (
                  <Input
                    key={name}
                    addonBefore={name}
                    value={paramValues[name] ?? ""}
                    onChange={(e) => setParamValues((prev) => ({ ...prev, [name]: e.target.value }))}
                    placeholder={`请输入参数 ${name} 的值`}
                  />
                ))}
                <Space wrap>
                  <Button type="primary" loading={paramExecBusy} icon={<Play size={13} />} onClick={() => void runParamExecuteBound()}>
                    驱动参数绑定执行
                  </Button>
                  <Button onClick={runParamDraft}>插入预览草稿</Button>
                  <Button icon={<Save size={13} />} onClick={handleSaveTemplate}>保存模板</Button>
                </Space>
                {paramExecResult && (
                  <Table
                    size="small"
                    pagination={{ pageSize: 10 }}
                    dataSource={paramExecResult.rows.map((r, i) => ({ ...r, __k: i }))}
                    rowKey="__k"
                    columns={paramExecResult.columns.map((c) => ({ title: c, dataIndex: c }))}
                  />
                )}
              </Space>
            ),
          },
          {
            key: "local-file",
            label: <span><FileSpreadsheet size={13} /> 文件查询与关联 (B4)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <div
                  onDragOver={(e) => e.preventDefault()}
                  onDrop={(e) => {
                    e.preventDefault();
                    const file = e.dataTransfer.files?.[0];
                    if (file) void handleFileDropOrPick(file);
                  }}
                  style={{ border: "1px dashed #94a3b8", borderRadius: 6, padding: 10, textAlign: "center" }}
                >
                  <Upload size={14} style={{ marginRight: 6 }} />
                  拖拽 CSV / TSV / JSON / GeoJSON / Parquet 到此处，或选择文件：
                  <input
                    type="file"
                    accept=".csv,.tsv,.json,.geojson,.parquet"
                    style={{ marginLeft: 8 }}
                    onChange={(e) => {
                      const f = e.target.files?.[0];
                      if (f) void handleFileDropOrPick(f);
                    }}
                  />
                </div>
                <Input.TextArea
                  rows={3}
                  value={localCsvText}
                  onChange={(e) => setLocalCsvText(e.target.value)}
                  placeholder="也可直接粘贴 CSV / JSON 文本，无需预建数据库表"
                />
                <Space wrap>
                  <Button onClick={() => parseLocalText(localFileName, localCsvText)}>解析当前内容</Button>
                  {localDataset && (
                    <>
                      <Input
                        allowClear
                        style={{ width: 170 }}
                        placeholder="本地行筛选…"
                        value={localFilterText}
                        onChange={(e) => setLocalFilterText(e.target.value)}
                      />
                      <Button icon={<Download size={13} />} onClick={() => void handleExportLocalCsv()}>导出 CSV</Button>
                    </>
                  )}
                  {localDataset && beforeSnap && (
                    <>
                      <Select
                        style={{ width: 140 }}
                        placeholder="查询快照键"
                        value={leftJoinKey || undefined}
                        onChange={setLeftJoinKey}
                        options={beforeSnap.columns.map((c) => ({ value: c, label: c }))}
                      />
                      <Select
                        style={{ width: 140 }}
                        placeholder="本地文件键"
                        value={rightJoinKey || undefined}
                        onChange={setRightJoinKey}
                        options={localDataset.columns.map((c) => ({ value: c, label: c }))}
                      />
                      <Button type="primary" onClick={runLocalJoin}>执行本地左关联</Button>
                    </>
                  )}
                </Space>
                {localDataset && (
                  <Space wrap>
                    {localDataset.columns.map((c) => (
                      <Tag key={c}>{c}: {localDataset.inferredTypes[c]}</Tag>
                    ))}
                    {localDataset.skippedRows > 0 && <Tag color="orange">跳过行 {localDataset.skippedRows}</Tag>}
                    {localDataset.encodingWarnings.map((w) => <Tag key={w} color="red">{w}</Tag>)}
                  </Space>
                )}
                {joinResult && (
                  <Table
                    size="small"
                    pagination={{ pageSize: 20 }}
                    dataSource={joinResult.rows.map((r, i) => ({ ...r, __k: i }))}
                    rowKey="__k"
                    columns={joinResult.columns.map((c) => ({ title: c, dataIndex: c }))}
                  />
                )}
              </Space>
            ),
          },
        ]}
      />
    </Drawer>
  );
}

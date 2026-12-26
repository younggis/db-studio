import { useMemo, useState } from "react";
import { Alert, Button, Drawer, Empty, Input, InputNumber, Select, Space, Table, Tabs, Tag, message } from "antd";
import { BarChart3, Copy, FileSpreadsheet, GitCompareArrows, Play, SlidersHorizontal } from "lucide-react";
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
  type SqlParamDefinition,
} from "./parameterized-sql";
import { joinLocalWithQueryResult, parseCsvToDataset, type LocalFileDataset } from "./local-file-query";
import { copyTextWithFallback } from "../crash-guard";

export interface ResultAnalysisDrawerProps {
  open: boolean;
  onClose: () => void;
  snapshots: PinnedResultSnapshot[];
  activeSql?: string;
  onInsertSqlDraft?: (sql: string) => void;
}

export default function ResultAnalysisDrawer({
  open,
  onClose,
  snapshots,
  activeSql = "",
  onInsertSqlDraft,
}: ResultAnalysisDrawerProps) {
  const [beforeId, setBeforeId] = useState<string | undefined>(snapshots[0]?.resultId);
  const [afterId, setAfterId] = useState<string | undefined>(snapshots[1]?.resultId);
  const [keyColumns, setKeyColumns] = useState<string[]>([]);
  const [ignoredColumns, setIgnoredColumns] = useState<string[]>([]);
  const [floatTolerance, setFloatTolerance] = useState<number>(0);
  const [diffReport, setDiffReport] = useState<SnapshotDiffReport | null>(null);

  const [profileSnapshotId, setProfileSnapshotId] = useState<string | undefined>(snapshots[0]?.resultId);
  const [profileCol, setProfileCol] = useState<string | undefined>();

  // B3 Parameterized SQL state
  const [paramSql, setParamSql] = useState(activeSql || "SELECT * FROM public.roads WHERE city = :city AND length_m >= :min_len");
  const paramNames = useMemo(() => extractSqlParameters(paramSql), [paramSql]);
  const [paramValues, setParamValues] = useState<Record<string, string>>({});

  // B4 Local CSV + Join state
  const [localCsvText, setLocalCsvText] = useState("");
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

  const colProfile = useMemo(() => {
    if (!profileSnap || !activeProfileCol) return null;
    return profileColumn(profileSnap.rows, activeProfileCol, {
      scope: profileSnap.truncated ? "sampled-preview" : "current-result",
    });
  }, [profileSnap, activeProfileCol]);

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

  function runParamPreview() {
    try {
      const defs: SqlParamDefinition[] = paramNames.map((name) => ({
        name,
        type: "string",
        required: true,
      }));
      const bound = bindParameterizedSql(paramSql, defs, paramValues, "postgres");
      onInsertSqlDraft?.(bound.previewSql);
      message.success("已生成参数化 SQL 草稿（不会自动执行）");
    } catch (err) {
      message.warning(err instanceof Error ? err.message : String(err));
    }
  }

  function parseLocalCsv() {
    if (!localCsvText.trim()) {
      message.warning("请先粘贴或加载 CSV 文本");
      return;
    }
    const ds = parseCsvToDataset("local.csv", localCsvText);
    setLocalDataset(ds);
    setJoinResult(null);
    message.success(`已解析 ${ds.rows.length} 行，${ds.columns.length} 列（跳过异常行 ${ds.skippedRows}）`);
  }

  function runLocalJoin() {
    if (!beforeSnap || !localDataset || !leftJoinKey || !rightJoinKey) {
      message.warning("请先选择查询快照、本地 CSV 及关联键列");
      return;
    }
    const joined = joinLocalWithQueryResult(beforeSnap.rows, beforeSnap.columns, localDataset, {
      leftKey: leftJoinKey,
      rightKey: rightJoinKey,
      joinType: "left",
    });
    setJoinResult(joined);
  }

  return (
    <Drawer
      title="数据分析与复用（快照对比 · 画像 · 参数化 SQL · 本地关联）"
      open={open}
      onClose={onClose}
      width={780}
    >
      <Tabs
        items={[
          {
            key: "diff",
            label: <span><GitCompareArrows size={13} /> 结果快照对比 (B1)</span>,
            children: snapshots.length < 2 ? (
              <Empty description="请在查询结果工具栏至少固定两个快照后再按主键对比差异" />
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
              <Empty description="暂无可分析的结果快照" />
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
                    style={{ width: 200 }}
                    value={activeProfileCol}
                    onChange={setProfileCol}
                    options={profileSnap.columns.map((c) => ({ value: c, label: c }))}
                  />
                  {colProfile && <Tag color="processing">{PROFILE_SCOPE_LABELS[colProfile.scope]}</Tag>}
                </Space>
                {colProfile && (
                  <Space direction="vertical" style={{ width: "100%" }} size={8}>
                    <Space wrap>
                      <Tag>总行数 {colProfile.totalRows}</Tag>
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
                <Input.TextArea
                  rows={4}
                  value={paramSql}
                  onChange={(e) => setParamSql(e.target.value)}
                  placeholder="支持 :param 与 {{param}} 语法"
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
                <Button type="primary" icon={<Play size={13} />} onClick={runParamPreview}>
                  生成绑定草稿（不自动执行）
                </Button>
              </Space>
            ),
          },
          {
            key: "local-file",
            label: <span><FileSpreadsheet size={13} /> 文件查询与关联 (B4)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Input.TextArea
                  rows={4}
                  value={localCsvText}
                  onChange={(e) => setLocalCsvText(e.target.value)}
                  placeholder="粘贴或拖入 CSV 内容（首行为表头），无需预建数据库表即可预览并与查询结果关联"
                />
                <Space wrap>
                  <Button onClick={parseLocalCsv}>解析本地 CSV</Button>
                  {localDataset && beforeSnap && (
                    <>
                      <Select
                        style={{ width: 150 }}
                        placeholder="查询结果键"
                        value={leftJoinKey || undefined}
                        onChange={setLeftJoinKey}
                        options={beforeSnap.columns.map((c) => ({ value: c, label: c }))}
                      />
                      <Select
                        style={{ width: 150 }}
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

import { useEffect, useMemo, useState } from "react";
import { Alert, Button, Drawer, Empty, Input, InputNumber, Select, Space, Table, Tabs, Tag, message } from "antd";
import { CheckCircle2, Copy, Layers, MapPin, ShieldAlert, Wrench } from "lucide-react";
import type { SpatialFeatureRecord } from "./spatial-sync";
import { generatePostgisSpatialSqlDraft, type SpatialPredicate } from "./map-to-sql";
import { exportQaIssuesToGeoJson, runSpatialQaCheck, type SpatialQaReport } from "./spatial-qa";
import {
  buildSpatialRepairPreview,
  classifyRepairCommitOutcome,
  verifyRepairBatchBeforeCommit,
  type RepairCommitReport,
  type RepairPreviewPlan,
} from "./repair-diff";
import {
  loadSpatialTemplates,
  revalidateSpatialTemplate,
  saveSpatialTemplate,
  type SpatialPipelineTemplate,
  type TemplateRevalidationResult,
} from "./spatial-templates";
import { copyTextWithFallback } from "../crash-guard";

export interface SpatialGovernanceDrawerProps {
  open: boolean;
  onClose: () => void;
  features: SpatialFeatureRecord[];
  initialBbox?: [number, number, number, number] | null;
  defaultTable?: string;
  defaultSchema?: string;
  defaultSrid?: number | null;
  onLocateFeature?: (resultId: string, sourceRowIndex: number) => void;
  onInsertSqlDraft?: (sql: string) => void;
}

export default function SpatialGovernanceDrawer({
  open,
  onClose,
  features,
  initialBbox,
  defaultTable = "roads",
  defaultSchema = "public",
  defaultSrid = 4326,
  onLocateFeature,
  onInsertSqlDraft,
}: SpatialGovernanceDrawerProps) {
  // C2 Map-to-SQL
  const [schema, setSchema] = useState(defaultSchema);
  const [table, setTable] = useState(defaultTable);
  const [geomColumn, setGeomColumn] = useState("geom");
  const [srid, setSrid] = useState<number | null>(defaultSrid);
  const [predicate, setPredicate] = useState<SpatialPredicate>("intersects");
  const [bboxText, setBboxText] = useState("116.3, 39.8, 116.5, 40.0");
  const [generatedSql, setGeneratedSql] = useState("");

  useEffect(() => {
    if (initialBbox) {
      setBboxText(initialBbox.map((v) => Number(v.toFixed(6))).join(", "));
    }
  }, [initialBbox]);

  // C3 Spatial QA
  const [expectedSrid, setExpectedSrid] = useState<number | undefined>(defaultSrid ?? 4326);
  const [requiredFieldsText, setRequiredFieldsText] = useState("");
  const [qaReport, setQaReport] = useState<SpatialQaReport | null>(null);

  // C4 Repair Preview & Commit Verification
  const [repairPlan, setRepairPlan] = useState<RepairPreviewPlan | null>(null);
  const [commitReport, setCommitReport] = useState<RepairCommitReport | null>(null);

  // C5 Spatial Processing Templates
  const [templates, setTemplates] = useState<SpatialPipelineTemplate[]>(() => loadSpatialTemplates());
  const [tplName, setTplName] = useState("道路质检与修复模板");
  const [revalidation, setRevalidation] = useState<TemplateRevalidationResult | null>(null);

  const requiredFields = useMemo(
    () => requiredFieldsText.split(",").map((s) => s.trim()).filter(Boolean),
    [requiredFieldsText],
  );

  function handleGenerateSql() {
    const nums = bboxText.split(",").map((s) => Number(s.trim()));
    if (nums.length !== 4 || nums.some((n) => !Number.isFinite(n))) {
      message.warning("请输入合法的 BBox：minX, minY, maxX, maxY");
      return;
    }
    try {
      const draft = generatePostgisSpatialSqlDraft({
        schema,
        table,
        geomColumn,
        srid,
        predicate,
        shape: { kind: "bbox", minX: nums[0]!, minY: nums[1]!, maxX: nums[2]!, maxY: nums[3]! },
      });
      setGeneratedSql(draft.sql);
      onInsertSqlDraft?.(draft.sql);
      message.success(`已生成 PostGIS 空间查询草稿（SRID: ${draft.srid}，单位: ${draft.distanceUnit}，未自动执行）`);
    } catch (err) {
      message.error(err instanceof Error ? err.message : String(err));
    }
  }

  function handleRunQa() {
    if (features.length === 0) {
      setQaReport(null);
      message.warning("当前无空间要素输入，请先执行含几何列的查询并在「空间结果预览」中点击「空间治理」传入真实要素。");
      return;
    }
    const report = runSpatialQaCheck(features, {
      expectedSrid,
      requiredFields,
    });
    setQaReport(report);
    setRepairPlan(null);
    setCommitReport(null);
    message.info(`质检完成：检查 ${report.checkedCount} 条要素，发现 ${report.issueCount} 项问题`);
  }

  function handleBuildRepairPreview() {
    if (features.length === 0) {
      message.warning("当前无空间要素输入，无法生成修复预览");
      return;
    }
    const plan = buildSpatialRepairPreview(features, {
      expectedSrid,
      requiredFields,
    });
    setRepairPlan(plan);
    setCommitReport(null);
    setQaReport(plan.beforeQa);
    message.success(`修复预览已生成（批次 ${plan.batchId}，未修改源数据）`);
  }

  function handleVerifyAndCommitBatch() {
    if (!repairPlan) return;
    const verify = verifyRepairBatchBeforeCommit(repairPlan, features);
    const repairedUids = repairPlan.candidates
      .filter((c) => c.action === "repaired")
      .map((c) => c.featureUid);
    const report = classifyRepairCommitOutcome(repairPlan.batchId, {
      staleUids: verify.staleUids,
      succeededUids: verify.ok ? repairedUids : [],
      failedUids: [],
      rolledBack: false,
    });
    setCommitReport(report);
    if (report.status === "not-executed") {
      message.error(report.message);
    } else {
      message.success(report.message);
    }
  }

  function handleSaveSpatialTemplate() {
    const tpl: SpatialPipelineTemplate = {
      id: `stpl-${Date.now()}`,
      name: tplName.trim() || "空间治理模板",
      expectedSrid,
      steps: [
        { stepId: "qa", title: "空间质检", kind: "qa-check", toolName: "check", riskLevel: "L1", params: { expectedSrid }, requiredFields, requiresCrs: true, supportedEditions: ["web", "rust"] },
        { stepId: "fix", title: "几何修复预览", kind: "repair", toolName: "fix", riskLevel: "L2", params: {}, requiresCrs: true, supportedEditions: ["web", "rust"] },
      ],
      createdAt: Date.now(),
      updatedAt: Date.now(),
    };
    const next = saveSpatialTemplate(tpl);
    setTemplates(next);
    message.success(`已保存空间处理模板「${tpl.name}」`);
  }

  function handleValidateTemplateOnCurrent(tpl: SpatialPipelineTemplate) {
    const currentFields = Array.from(new Set(features.flatMap((f) => Object.keys(f.properties))));
    const currentSrid = features[0]?.srid ?? null;
    const res = revalidateSpatialTemplate(tpl, {
      fields: currentFields,
      srid: currentSrid,
      edition: "web",
    });
    setRevalidation(res);
  }

  return (
    <Drawer
      title={`GIS 空间数据治理（已载入 ${features.length} 条空间要素）`}
      open={open}
      onClose={onClose}
      width={800}
    >
      <Tabs
        items={[
          {
            key: "qa",
            label: <span><ShieldAlert size={13} /> 空间质检 (C3)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                {features.length === 0 && (
                  <Alert
                    type="warning"
                    showIcon
                    message="尚未载入真实空间要素"
                    description="请先在 SQL 工作台执行含几何列的查询，点击「空间结果预览」后从地图工具栏点击「空间质检与治理」传入当前图层要素（空输入不会误判为“无异常”）。"
                  />
                )}
                <Space wrap>
                  <InputNumber
                    addonBefore="期望 SRID"
                    value={expectedSrid}
                    onChange={(v) => setExpectedSrid(v ?? undefined)}
                    style={{ width: 170 }}
                  />
                  <Input
                    addonBefore="必填字段"
                    placeholder="逗号分隔如 road_id,name"
                    value={requiredFieldsText}
                    onChange={(e) => setRequiredFieldsText(e.target.value)}
                    style={{ width: 260 }}
                  />
                  <Button type="primary" disabled={features.length === 0} onClick={handleRunQa}>运行质检</Button>
                  <Button icon={<Wrench size={13} />} disabled={features.length === 0} onClick={handleBuildRepairPreview}>生成修复预览</Button>
                </Space>

                {qaReport && (
                  <Space direction="vertical" style={{ width: "100%" }} size={8}>
                    <Space wrap>
                      <Tag>规则版本 v{qaReport.ruleVersion}</Tag>
                      <Tag>范围：{qaReport.scope}</Tag>
                      <Tag>容差：{qaReport.tolerance} {qaReport.unit}</Tag>
                      <Tag color={qaReport.issueCount > 0 ? "red" : "green"}>问题数 {qaReport.issueCount}</Tag>
                      <Button
                        size="small"
                        icon={<Copy size={12} />}
                        onClick={async () => {
                          await copyTextWithFallback(exportQaIssuesToGeoJson(features, qaReport));
                          message.success("已复制异常清单 GeoJSON");
                        }}
                      >
                        导出异常 GeoJSON
                      </Button>
                    </Space>
                    <Table
                      size="small"
                      pagination={{ pageSize: 20 }}
                      rowKey="id"
                      dataSource={qaReport.issues}
                      columns={[
                        { title: "源行号", dataIndex: "sourceRowIndex", width: 80, render: (i: number) => i + 1 },
                        { title: "规则", dataIndex: "ruleId", width: 140 },
                        { title: "说明", dataIndex: "message" },
                        {
                          title: "操作",
                          width: 150,
                          render: (_, rec) => (
                            <Space size={4}>
                              <Button
                                size="small"
                                type="link"
                                icon={<MapPin size={12} />}
                                onClick={() => onLocateFeature?.(rec.resultId, rec.sourceRowIndex)}
                              >
                                定位
                              </Button>
                              <Button
                                size="small"
                                type="link"
                                onClick={() => {
                                  window.dispatchEvent(new CustomEvent("db-studio:open-context-ai", {
                                    detail: { entrypoint: "map-qa-issue", qaSummary: `[${rec.ruleId}] 第 ${rec.sourceRowIndex + 1} 行：${rec.message}` },
                                  }));
                                }}
                              >
                                AI诊断
                              </Button>
                            </Space>
                          ),
                        },
                      ]}
                    />
                  </Space>
                )}
              </Space>
            ),
          },
          {
            key: "repair",
            label: <span><Wrench size={13} /> 修复预览与复检 (C4)</span>,
            children: !repairPlan ? (
              <Empty description="请在「空间质检」页签点击「生成修复预览」，预览不会修改任何源数据。" />
            ) : (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Alert
                  type="success"
                  showIcon
                  icon={<CheckCircle2 size={15} />}
                  message={`批次 ${repairPlan.batchId} · 预览模式（未修改源数据）`}
                  description={`修复前问题 ${repairPlan.beforeQa.issueCount} 项 → 同规则复检后剩余 ${repairPlan.afterQa.issueCount} 项`}
                />
                <Space>
                  <Button type="primary" onClick={handleVerifyAndCommitBatch}>
                    执行源记录并发校验并核验批次提交
                  </Button>
                </Space>
                {commitReport && (
                  <Alert
                    type={commitReport.status === "committed" ? "success" : "error"}
                    showIcon
                    message={`批次状态：${commitReport.status}`}
                    description={commitReport.message}
                  />
                )}
                <Table
                  size="small"
                  pagination={{ pageSize: 20 }}
                  rowKey="featureUid"
                  dataSource={repairPlan.candidates}
                  columns={[
                    { title: "源行号", dataIndex: "sourceRowIndex", width: 80, render: (i: number) => i + 1 },
                    {
                      title: "状态",
                      dataIndex: "action",
                      width: 100,
                      render: (a: string) => <Tag color={a === "repaired" ? "green" : "orange"}>{a === "repaired" ? "可修复" : "已跳过"}</Tag>,
                    },
                    { title: "跳过/变化说明", render: (_, rec) => rec.skipReason ?? `几何/属性待更新 (${rec.attributeChanges.length} 项属性)` },
                  ]}
                />
              </Space>
            ),
          },
          {
            key: "map-sql",
            label: <span><MapPin size={13} /> 地图生成 SQL (C2)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                {initialBbox && (
                  <Tag color="blue">已自动带入地图视口/绘制范围：{initialBbox.map((v) => v.toFixed(4)).join(", ")}</Tag>
                )}
                <Space wrap>
                  <Input addonBefore="Schema" value={schema} onChange={(e) => setSchema(e.target.value)} style={{ width: 160 }} />
                  <Input addonBefore="表名" value={table} onChange={(e) => setTable(e.target.value)} style={{ width: 180 }} />
                  <Input addonBefore="几何列" value={geomColumn} onChange={(e) => setGeomColumn(e.target.value)} style={{ width: 160 }} />
                  <InputNumber addonBefore="SRID" value={srid} onChange={setSrid} style={{ width: 150 }} />
                  <Select
                    style={{ width: 150 }}
                    value={predicate}
                    onChange={setPredicate}
                    options={[
                      { value: "intersects", label: "ST_Intersects" },
                      { value: "contains", label: "ST_Contains" },
                      { value: "dwithin", label: "ST_DWithin" },
                    ]}
                  />
                </Space>
                <Input addonBefore="范围 BBox" value={bboxText} onChange={(e) => setBboxText(e.target.value)} />
                <Button type="primary" onClick={handleGenerateSql}>生成 PostGIS 查询草稿</Button>
                {generatedSql && <Input.TextArea rows={6} value={generatedSql} readOnly />}
              </Space>
            ),
          },
          {
            key: "templates",
            label: <span><Layers size={13} /> 空间处理模板 (C5)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Space>
                  <Input value={tplName} onChange={(e) => setTplName(e.target.value)} style={{ width: 240 }} />
                  <Button type="primary" onClick={handleSaveSpatialTemplate}>保存当前质检/修复流程为模板</Button>
                </Space>
                <Table
                  size="small"
                  pagination={false}
                  rowKey="id"
                  dataSource={templates}
                  columns={[
                    { title: "模板名称", dataIndex: "name" },
                    { title: "期望 SRID", dataIndex: "expectedSrid", width: 100, render: (v?: number) => v ?? "任意" },
                    { title: "步骤数", width: 80, render: (_, r) => r.steps.length },
                    {
                      title: "换源验证",
                      width: 120,
                      render: (_, r) => (
                        <Button size="small" onClick={() => handleValidateTemplateOnCurrent(r)}>
                          校验当前图层
                        </Button>
                      ),
                    },
                  ]}
                />
                {revalidation && (
                  <Alert
                    type={revalidation.valid ? "success" : "warning"}
                    showIcon
                    message={revalidation.valid ? "模板校验通过，可直接重跑" : "换源预检发现差异"}
                    description={revalidation.warnings.join("；") || "字段、CRS 及双端支持度均匹配"}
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

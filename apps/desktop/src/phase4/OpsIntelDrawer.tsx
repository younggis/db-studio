import { useEffect, useMemo, useRef, useState } from "react";
import { Alert, Button, Checkbox, Drawer, Input, InputNumber, Select, Space, Switch, Table, Tabs, Tag, message } from "antd";
import { Activity, Bot, Copy, GitBranch, Package, Play, RefreshCw, TerminalSquare } from "lucide-react";
import {
  buildMonitoringSnapshot,
  buildPgExplainSql,
  createPanelPoller,
  PG_ACTIVE_SESSIONS_SQL,
  PG_LOCK_BLOCKING_SQL,
  type ExplainPlanMode,
  type MonitoringSnapshot,
} from "./db-monitoring";
import { buildConnectionFailureContext, getRemoteOpsBinding, saveRemoteOpsBinding } from "./remote-ops-binding";
import { buildContextAiPreview, type ContextAiEntrypoint, type ContextAiInput } from "./contextual-ai";
import {
  canExecuteWorkflowStep,
  markWorkflowStepFailed,
  updateWorkflowStepParams,
  type ReusableWorkflowState,
} from "./reusable-workflow";
import {
  exportTeamConfigV2,
  mergeIncomingByStrategy,
  previewTeamConfigImport,
  type ImportConflictStrategy,
  type TeamConfigExportSelection,
  type TeamConfigImportPreview,
  type TeamConfigV2Bundle,
} from "./team-config-v2";
import { getActiveProjectId } from "../phase1/workspace-session";
import { loadParameterizedTemplates, saveParameterizedTemplate } from "../phase2/parameterized-sql";
import { loadExchangeProfiles, saveExchangeProfile } from "../phase2/exchange-profiles";
import { loadWorkspaceLayout } from "../workspace-layout";
import { copyTextWithFallback } from "../crash-guard";

export interface OpsIntelDrawerProps {
  open: boolean;
  onClose: () => void;
  connectionId?: string;
  connectionName?: string;
  engine?: string;
  activeSql?: string;
  initialTab?: string;
  initialAiContext?: Partial<ContextAiInput> | null;
  initialFailureError?: string | null;
  onInsertSqlDraft?: (sql: string) => void;
  onOpenNetDiag?: (host: string, port: number, label?: string) => void;
}

const DEFAULT_WORKFLOW: ReusableWorkflowState = {
  workflowId: "wf-road-qa",
  name: "道路巡检与修复工作流",
  approvedStepIds: [],
  steps: [
    { stepId: "s1", title: "只读空间质检", toolName: "check", riskLevel: "L1", isWriteStep: false, dependsOn: [], params: { tolerance: 0.0001 }, status: "pending" },
    { stepId: "s2", title: "生成修复预览", toolName: "fix", riskLevel: "L2", isWriteStep: false, dependsOn: ["s1"], params: {}, status: "pending" },
    { stepId: "s3", title: "写入修复批次", toolName: "commit_repair", riskLevel: "L3", isWriteStep: true, dependsOn: ["s2"], params: {}, status: "pending" },
  ],
};

export default function OpsIntelDrawer({
  open,
  onClose,
  connectionId = "default",
  connectionName = "当前连接",
  engine = "postgres",
  activeSql = "SELECT * FROM public.roads LIMIT 100",
  initialTab,
  initialAiContext,
  initialFailureError,
  onInsertSqlDraft,
  onOpenNetDiag,
}: OpsIntelDrawerProps) {
  const projectId = getActiveProjectId();
  const [activeTab, setActiveTab] = useState(initialTab || "monitor");

  useEffect(() => {
    if (initialTab) setActiveTab(initialTab);
  }, [initialTab]);

  // D1 Monitoring state + auto-stopping poller
  const [explainMode, setExplainMode] = useState<ExplainPlanMode>("static-estimate");
  const explainSpec = useMemo(() => buildPgExplainSql(activeSql, explainMode), [activeSql, explainMode]);
  const [sessionsSnap, setSessionsSnap] = useState<MonitoringSnapshot<Record<string, unknown>> | null>(null);
  const [locksSnap, setLocksSnap] = useState<MonitoringSnapshot<Record<string, unknown>> | null>(null);
  const [pollingEnabled, setPollingEnabled] = useState(false);
  const pollerRef = useRef<ReturnType<typeof createPanelPoller> | null>(null);

  async function collectMonitoringOnce() {
    if (!connectionId || connectionId === "default") {
      message.warning("请先选择一个数据库连接");
      return;
    }
    try {
      const res = await window.dbStudio.database.query(connectionId, PG_ACTIVE_SESSIONS_SQL, [], `mon-sess-${Date.now()}`);
      setSessionsSnap(buildMonitoringSnapshot({ dataSource: "pg_stat_activity", items: res.rows }));
    } catch (err) {
      setSessionsSnap(buildMonitoringSnapshot({
        dataSource: "pg_stat_activity",
        errorMessage: err instanceof Error ? err.message : String(err),
      }));
    }
    try {
      const res = await window.dbStudio.database.query(connectionId, PG_LOCK_BLOCKING_SQL, [], `mon-lock-${Date.now()}`);
      setLocksSnap(buildMonitoringSnapshot({ dataSource: "pg_blocking_pids", items: res.rows }));
    } catch (err) {
      setLocksSnap(buildMonitoringSnapshot({
        dataSource: "pg_blocking_pids",
        errorMessage: err instanceof Error ? err.message : String(err),
      }));
    }
  }

  // Stop polling immediately when drawer closes or toggle turns off
  useEffect(() => {
    if (!open || !pollingEnabled) {
      pollerRef.current?.stop();
      pollerRef.current = null;
      return;
    }
    const poller = createPanelPoller(() => void collectMonitoringOnce(), 5000);
    pollerRef.current = poller;
    poller.start();
    return () => {
      poller.stop();
      pollerRef.current = null;
    };
  }, [open, pollingEnabled, connectionId]);

  // D2 Remote Ops binding — Blocker 4 FIX: strictly re-sync form state whenever projectId or connectionId changes!
  const [diagHost, setDiagHost] = useState("127.0.0.1");
  const [diagPort, setDiagPort] = useState(5432);
  const [sshLabel, setSshLabel] = useState("");
  const [remoteDir, setRemoteDir] = useState("/var/log/postgresql");

  useEffect(() => {
    const binding = getRemoteOpsBinding(projectId, connectionId);
    setDiagHost(binding?.diagHost ?? "127.0.0.1");
    setDiagPort(binding?.diagPort ?? 5432);
    setSshLabel(binding?.sshLabel ?? "");
    setRemoteDir(binding?.remoteDirectory ?? "/var/log/postgresql");
  }, [projectId, connectionId]);

  // D3 Contextual AI — auto-populated from 4 business entrypoints
  const [aiEntry, setAiEntry] = useState<ContextAiEntrypoint>("sql-error");
  const [aiErrText, setAiErrText] = useState("");
  const [aiQaSummary, setAiQaSummary] = useState("");
  const [includeSampleData, setIncludeSampleData] = useState(false);

  useEffect(() => {
    if (initialAiContext) {
      if (initialAiContext.entrypoint) setAiEntry(initialAiContext.entrypoint);
      if (initialAiContext.errorMessage !== undefined) setAiErrText(initialAiContext.errorMessage);
      if (initialAiContext.qaSummary !== undefined) setAiQaSummary(initialAiContext.qaSummary);
    }
  }, [initialAiContext]);

  const aiPreview = useMemo(
    () =>
      buildContextAiPreview({
        entrypoint: aiEntry,
        engine,
        sql: initialAiContext?.sql ?? activeSql,
        errorMessage: aiErrText,
        qaSummary: aiQaSummary || undefined,
        tableName: initialAiContext?.tableName,
        columns: initialAiContext?.columns,
        selectedRowCount: initialAiContext?.selectedRowCount,
        sampleRows: initialAiContext?.sampleRows,
        includeSampleData,
      }),
    [aiEntry, engine, initialAiContext, activeSql, aiErrText, aiQaSummary, includeSampleData],
  );

  // D4 Interactive Reusable Workflow state
  const [workflow, setWorkflow] = useState<ReusableWorkflowState>(DEFAULT_WORKFLOW);
  const [step1Tol, setStep1Tol] = useState<number>(0.0001);

  function handleUpdateUpstreamTol(nextTol: number) {
    setStep1Tol(nextTol);
    setWorkflow((wf) => updateWorkflowStepParams(wf, "s1", { tolerance: nextTol }));
    message.info("已修改上游参数，下游步骤已自动失效并清除旧审批");
  }

  function handleToggleApproval(stepId: string, checked: boolean) {
    setWorkflow((wf) => ({
      ...wf,
      approvedStepIds: checked
        ? Array.from(new Set([...wf.approvedStepIds, stepId]))
        : wf.approvedStepIds.filter((id) => id !== stepId),
    }));
  }

  function handleRunWorkflowStep(stepId: string) {
    const guard = canExecuteWorkflowStep(workflow, stepId);
    if (!guard.allowed) {
      message.warning(guard.reason);
      return;
    }
    setWorkflow((wf) => ({
      ...wf,
      steps: wf.steps.map((s) =>
        s.stepId === stepId
          ? {
              ...s,
              status: "completed" as const,
              outputSummary: `已完成 (${new Date().toLocaleTimeString("zh-CN", { hour12: false })})`,
              committedWriteBatchId: s.isWriteStep ? `batch-${Date.now()}` : s.committedWriteBatchId,
            }
          : s,
      ),
    }));
    message.success(`步骤 ${stepId} 执行完成`);
  }

  // D5 Team Config v2 Export & Import Conflict Preview
  const [exportSel, setExportSel] = useState<TeamConfigExportSelection>({
    includeLayouts: true,
    includeSqlTemplates: true,
    includeExchangeProfiles: true,
    includeSpatialQaRules: true,
  });
  const [importJsonText, setImportJsonText] = useState("");
  const [importPreview, setImportPreview] = useState<{ bundle: TeamConfigV2Bundle; preview: TeamConfigImportPreview } | null>(null);
  const [conflictStrategy, setConflictStrategy] = useState<ImportConflictStrategy>("skip");

  function handleSaveBinding() {
    saveRemoteOpsBinding({
      projectId,
      connectionId,
      diagHost: diagHost.trim() || "127.0.0.1",
      diagPort,
      sshLabel: sshLabel.trim() || undefined,
      remoteDirectory: remoteDir.trim() || undefined,
    });
    message.success(`已保存项目 "${projectId}" 下连接 "${connectionName}" 的远程运维关联`);
  }

  function handleLaunchDiag() {
    const ctx = buildConnectionFailureContext({
      projectId,
      connectionId,
      fallbackHost: diagHost,
      fallbackPort: diagPort,
      errorMessage: initialFailureError || "手动发起连通性检查",
    });
    onOpenNetDiag?.(ctx.host, ctx.port, ctx.terminalConfirmationText);
    message.info(ctx.terminalConfirmationText);
  }

  async function handleExportTeamV2() {
    const layout = loadWorkspaceLayout();
    const bundle = exportTeamConfigV2(
      {
        projectLayouts: { [projectId]: { sidebarWidth: layout.sidebarWidth, editorShare: layout.editorShare } },
        parameterizedSqlTemplates: loadParameterizedTemplates(),
        gisExchangeProfiles: loadExchangeProfiles(),
        spatialQaRules: [{ id: "default-qa", name: "默认空间质检规则", config: { expectedSrid: 4326, tolerance: 1e-6 } }],
      },
      exportSel,
    );
    await copyTextWithFallback(JSON.stringify(bundle, null, 2));
    message.success("已复制脱敏团队配置包 v2 JSON（不含凭据、草稿正文、原始结果和本地路径）");
  }

  function handlePreviewTeamImport() {
    try {
      const parsed = JSON.parse(importJsonText) as TeamConfigV2Bundle;
      const preview = previewTeamConfigImport(parsed, {
        templateIds: loadParameterizedTemplates().map((t) => t.id),
        exchangeProfileIds: loadExchangeProfiles().map((p) => p.id),
        qaRuleIds: ["default-qa"],
      });
      setImportPreview({ bundle: parsed, preview });
    } catch (err) {
      message.error(`配置包 JSON 解析失败：${err instanceof Error ? err.message : String(err)}`);
    }
  }

  function handleApplyTeamImport() {
    if (!importPreview || !importPreview.preview.compatible) return;
    if (importPreview.bundle.parameterizedSqlTemplates) {
      const merged = mergeIncomingByStrategy(
        loadParameterizedTemplates(),
        importPreview.bundle.parameterizedSqlTemplates,
        conflictStrategy,
      );
      merged.forEach((t) => saveParameterizedTemplate(t));
    }
    if (importPreview.bundle.gisExchangeProfiles) {
      const merged = mergeIncomingByStrategy(
        loadExchangeProfiles(),
        importPreview.bundle.gisExchangeProfiles.map((p) => ({ ...p, history: [] })),
        conflictStrategy,
      );
      merged.forEach((p) => saveExchangeProfile(p));
    }
    message.success(`已按「${conflictStrategy}」策略完成团队配置包 v2 合并导入`);
    setImportPreview(null);
  }

  return (
    <Drawer
      title="智能化与运维诊断中心（监控 · 远程关联 · 上下文 AI · 工作流 · 团队配置）"
      open={open}
      onClose={onClose}
      width={820}
    >
      <Tabs
        activeKey={activeTab}
        onChange={setActiveTab}
        items={[
          {
            key: "monitor",
            label: <span><Activity size={13} /> 数据库监控 (D1)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Space wrap>
                  <Button type="primary" icon={<RefreshCw size={13} />} onClick={() => void collectMonitoringOnce()}>
                    立即采集会话与锁链
                  </Button>
                  <span>定时轮询 (5s，关闭抽屉自动停止)：</span>
                  <Switch checked={pollingEnabled} onChange={setPollingEnabled} size="small" />
                  <Button onClick={() => onInsertSqlDraft?.(PG_ACTIVE_SESSIONS_SQL)}>插入会话 SQL</Button>
                  <Button onClick={() => onInsertSqlDraft?.(PG_LOCK_BLOCKING_SQL)}>插入锁链 SQL</Button>
                </Space>
                {sessionsSnap && (
                  sessionsSnap.permissionStatus !== "ok" ? (
                    <Alert type="error" showIcon message={sessionsSnap.permissionNotice} />
                  ) : (
                    <Tag color="green">
                      来源 {sessionsSnap.dataSource} · 采集于 {new Date(sessionsSnap.collectedAt).toLocaleTimeString("zh-CN", { hour12: false })} · 活动会话 {sessionsSnap.items?.length ?? 0}
                    </Tag>
                  )
                )}
                {locksSnap && (
                  locksSnap.permissionStatus !== "ok" ? (
                    <Alert type="error" showIcon message={locksSnap.permissionNotice} />
                  ) : (
                    <Tag color={locksSnap.items && locksSnap.items.length > 0 ? "red" : "blue"}>
                      阻塞链 ({locksSnap.dataSource})：{locksSnap.items?.length ?? 0} 条
                    </Tag>
                  )
                )}
                <Space>
                  <Button
                    type={explainMode === "static-estimate" ? "primary" : "default"}
                    onClick={() => setExplainMode("static-estimate")}
                  >
                    静态计划 (EXPLAIN)
                  </Button>
                  <Button
                    type={explainMode === "actual-execution" ? "primary" : "default"}
                    danger={explainMode === "actual-execution"}
                    onClick={() => setExplainMode("actual-execution")}
                  >
                    实际执行 (EXPLAIN ANALYZE)
                  </Button>
                </Space>
                {explainSpec.warning && <Alert type="warning" showIcon message={explainSpec.warning} />}
                <Input.TextArea rows={3} value={explainSpec.sql} readOnly />
                <Button onClick={() => onInsertSqlDraft?.(explainSpec.sql)}>插入执行计划草稿（不自动执行）</Button>
              </Space>
            ),
          },
          {
            key: "remote-bind",
            label: <span><TerminalSquare size={13} /> 远程运维关联 (D2)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Tag color="blue">项目隔离域：{projectId} · 连接：{connectionName} ({connectionId})</Tag>
                {initialFailureError && (
                  <Alert type="warning" showIcon message="已带入连接/查询失败上下文" description={initialFailureError} />
                )}
                <Input addonBefore="诊断主机" value={diagHost} onChange={(e) => setDiagHost(e.target.value)} />
                <InputNumber addonBefore="诊断端口" value={diagPort} onChange={(v) => setDiagPort(v ?? 5432)} />
                <Input addonBefore="关联 SSH 标签" value={sshLabel} onChange={(e) => setSshLabel(e.target.value)} placeholder="例如 prod-pg-01" />
                <Input addonBefore="关联远程目录" value={remoteDir} onChange={(e) => setRemoteDir(e.target.value)} />
                <Space>
                  <Button type="primary" onClick={handleSaveBinding}>保存关联绑定</Button>
                  <Button onClick={handleLaunchDiag}>带上下文进入网络诊断</Button>
                </Space>
              </Space>
            ),
          },
          {
            key: "context-ai",
            label: <span><Bot size={13} /> 上下文 AI 诊断 (D3)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Space wrap>
                  {(["sql-error", "result-selection", "table-schema", "map-qa-issue"] as ContextAiEntrypoint[]).map((ep) => (
                    <Button key={ep} size="small" type={aiEntry === ep ? "primary" : "default"} onClick={() => setAiEntry(ep)}>
                      {ep}
                    </Button>
                  ))}
                  <span>附带少量样例行：</span>
                  <Switch checked={includeSampleData} onChange={setIncludeSampleData} size="small" />
                </Space>
                <Input.TextArea
                  rows={2}
                  value={aiErrText}
                  onChange={(e) => setAiErrText(e.target.value)}
                  placeholder="SQL 报错或问题摘要（自动脱敏后再发送）"
                />
                <Alert
                  type="success"
                  showIcon
                  message="本地离线诊断（模型不可用时仍可使用）"
                  description={aiPreview.localDiagnostics.join(" ")}
                />
                <Tag color={aiPreview.omittedBusinessData ? "green" : "orange"}>
                  {aiPreview.omittedBusinessData ? "已默认剥离完整业务数据" : "已启用有限样例行预览"}
                </Tag>
                <Input.TextArea rows={7} value={aiPreview.sanitizedPayload} readOnly />
              </Space>
            ),
          },
          {
            key: "workflow",
            label: <span><GitBranch size={13} /> 可复用工作流 (D4)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Space wrap>
                  <InputNumber
                    addonBefore="上游步骤 s1 容差"
                    step={0.0001}
                    value={step1Tol}
                    onChange={(v) => handleUpdateUpstreamTol(v ?? 0.0001)}
                  />
                  <Button size="small" danger onClick={() => setWorkflow((wf) => markWorkflowStepFailed(wf, "s2", "模拟步骤失败"))}>
                    模拟 s2 失败（保留 s1）
                  </Button>
                </Space>
                <Table
                  size="small"
                  pagination={false}
                  rowKey="stepId"
                  dataSource={workflow.steps}
                  columns={[
                    { title: "步骤", dataIndex: "title" },
                    { title: "风险", dataIndex: "riskLevel", width: 65, render: (r: string) => <Tag color={r === "L3" ? "red" : r === "L2" ? "gold" : "green"}>{r}</Tag> },
                    { title: "状态", dataIndex: "status", width: 95, render: (s: string) => <Tag color={s === "completed" ? "green" : s === "stale" ? "orange" : s === "failed" ? "red" : "default"}>{s}</Tag> },
                    {
                      title: "审批",
                      width: 80,
                      render: (_, s) =>
                        s.riskLevel === "L1" ? "自动" : (
                          <Checkbox
                            checked={workflow.approvedStepIds.includes(s.stepId)}
                            onChange={(e) => handleToggleApproval(s.stepId, e.target.checked)}
                          >
                            批准
                          </Checkbox>
                        ),
                    },
                    {
                      title: "执行",
                      width: 90,
                      render: (_, s) => (
                        <Button size="small" icon={<Play size={11} />} onClick={() => handleRunWorkflowStep(s.stepId)}>
                          运行
                        </Button>
                      ),
                    },
                  ]}
                />
              </Space>
            ),
          },
          {
            key: "team-v2",
            label: <span><Package size={13} /> 团队配置共享 (D5)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Alert
                  type="info"
                  showIcon
                  message="选择性导出团队配置包 v2（自动剔除凭据、草稿正文、原始查询结果及本机敏感路径）"
                />
                <Space wrap>
                  <Checkbox checked={exportSel.includeLayouts} onChange={(e) => setExportSel((s) => ({ ...s, includeLayouts: e.target.checked }))}>项目布局偏好</Checkbox>
                  <Checkbox checked={exportSel.includeSqlTemplates} onChange={(e) => setExportSel((s) => ({ ...s, includeSqlTemplates: e.target.checked }))}>参数化 SQL 模板</Checkbox>
                  <Checkbox checked={exportSel.includeExchangeProfiles} onChange={(e) => setExportSel((s) => ({ ...s, includeExchangeProfiles: e.target.checked }))}>GIS 交换方案</Checkbox>
                  <Checkbox checked={exportSel.includeSpatialQaRules} onChange={(e) => setExportSel((s) => ({ ...s, includeSpatialQaRules: e.target.checked }))}>空间质检规则集</Checkbox>
                </Space>
                <Button type="primary" icon={<Copy size={13} />} onClick={() => void handleExportTeamV2()}>
                  生成并复制脱敏配置包 v2
                </Button>
                <Input.TextArea
                  rows={4}
                  value={importJsonText}
                  onChange={(e) => setImportJsonText(e.target.value)}
                  placeholder="粘贴团队配置包 v2 JSON 进行导入前冲突预览与合并"
                />
                <Space wrap>
                  <Button onClick={handlePreviewTeamImport}>预检导入冲突</Button>
                  <Select
                    style={{ width: 150 }}
                    value={conflictStrategy}
                    onChange={setConflictStrategy}
                    options={[
                      { value: "skip", label: "冲突时跳过" },
                      { value: "overwrite", label: "冲突时覆盖" },
                      { value: "rename", label: "冲突时重命名保留" },
                    ]}
                  />
                  <Button type="primary" disabled={!importPreview || !importPreview.preview.compatible} onClick={handleApplyTeamImport}>
                    确认合并导入
                  </Button>
                </Space>
                {importPreview && (
                  <Alert
                    type={importPreview.preview.compatible ? "info" : "error"}
                    showIcon
                    message={importPreview.preview.versionWarning ?? `共 ${importPreview.preview.totalIncomingItems} 项待导入，检测到 ${importPreview.preview.conflicts.length} 项冲突`}
                    description={importPreview.preview.conflicts.map((c) => `${c.section}: ${c.name}`).join("；") || "无冲突"}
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

import { useMemo, useState } from "react";
import { Alert, Button, Checkbox, Drawer, Input, InputNumber, Space, Switch, Tabs, Tag, message } from "antd";
import { Activity, Bot, Copy, GitBranch, Package, TerminalSquare } from "lucide-react";
import { buildPgExplainSql, PG_ACTIVE_SESSIONS_SQL, PG_LOCK_BLOCKING_SQL, type ExplainPlanMode } from "./db-monitoring";
import { buildConnectionFailureContext, getRemoteOpsBinding, saveRemoteOpsBinding } from "./remote-ops-binding";
import { buildContextAiPreview, type ContextAiEntrypoint } from "./contextual-ai";
import { exportTeamConfigV2, type TeamConfigExportSelection } from "./team-config-v2";
import { getActiveProjectId } from "../phase1/workspace-session";
import { loadParameterizedTemplates } from "../phase2/parameterized-sql";
import { loadExchangeProfiles } from "../phase2/exchange-profiles";
import { copyTextWithFallback } from "../crash-guard";

export interface OpsIntelDrawerProps {
  open: boolean;
  onClose: () => void;
  connectionId?: string;
  connectionName?: string;
  engine?: string;
  activeSql?: string;
  onInsertSqlDraft?: (sql: string) => void;
  onOpenNetDiag?: (host: string, port: number, label?: string) => void;
}

export default function OpsIntelDrawer({
  open,
  onClose,
  connectionId = "default",
  connectionName = "当前连接",
  engine = "postgres",
  activeSql = "SELECT * FROM public.roads LIMIT 100",
  onInsertSqlDraft,
  onOpenNetDiag,
}: OpsIntelDrawerProps) {
  const projectId = getActiveProjectId();

  // D1 EXPLAIN mode
  const [explainMode, setExplainMode] = useState<ExplainPlanMode>("static-estimate");
  const explainSpec = useMemo(() => buildPgExplainSql(activeSql, explainMode), [activeSql, explainMode]);

  // D2 Remote Ops binding
  const existingBinding = useMemo(
    () => getRemoteOpsBinding(projectId, connectionId),
    [projectId, connectionId],
  );
  const [diagHost, setDiagHost] = useState(existingBinding?.diagHost ?? "127.0.0.1");
  const [diagPort, setDiagPort] = useState(existingBinding?.diagPort ?? 5432);
  const [sshLabel, setSshLabel] = useState(existingBinding?.sshLabel ?? "");
  const [remoteDir, setRemoteDir] = useState(existingBinding?.remoteDirectory ?? "/var/log/postgresql");

  // D3 Contextual AI
  const [aiEntry, setAiEntry] = useState<ContextAiEntrypoint>("sql-error");
  const [aiErrText, setAiErrText] = useState("");
  const [includeSampleData, setIncludeSampleData] = useState(false);
  const aiPreview = useMemo(
    () =>
      buildContextAiPreview({
        entrypoint: aiEntry,
        engine,
        sql: activeSql,
        errorMessage: aiErrText,
        includeSampleData,
      }),
    [aiEntry, engine, activeSql, aiErrText, includeSampleData],
  );

  // D5 Team Config v2 selective export
  const [exportSel, setExportSel] = useState<TeamConfigExportSelection>({
    includeLayouts: true,
    includeSqlTemplates: true,
    includeExchangeProfiles: true,
    includeSpatialQaRules: true,
  });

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
      errorMessage: "手动发起连通性检查",
    });
    onOpenNetDiag?.(ctx.host, ctx.port, ctx.terminalConfirmationText);
    message.info(ctx.terminalConfirmationText);
  }

  async function handleExportTeamV2() {
    const bundle = exportTeamConfigV2(
      {
        parameterizedSqlTemplates: loadParameterizedTemplates(),
        gisExchangeProfiles: loadExchangeProfiles(),
        spatialQaRules: [],
      },
      exportSel,
    );
    await copyTextWithFallback(JSON.stringify(bundle, null, 2));
    message.success("已复制脱敏团队配置包 v2 JSON（不含凭据、草稿正文、原始结果和本地路径）");
  }

  return (
    <Drawer
      title="智能化与运维诊断中心（监控 · 远程关联 · 上下文 AI · 团队配置）"
      open={open}
      onClose={onClose}
      width={760}
    >
      <Tabs
        items={[
          {
            key: "monitor",
            label: <span><Activity size={13} /> 数据库监控 (D1)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Alert
                  type="info"
                  showIcon
                  message="监控视图将明确标注采集时间、权限和数据来源；缺少权限时提示权限不足，绝不显示为 0。"
                />
                <Space wrap>
                  <Button onClick={() => onInsertSqlDraft?.(PG_ACTIVE_SESSIONS_SQL)}>
                    插入活动会话与慢查询 SQL 草稿
                  </Button>
                  <Button onClick={() => onInsertSqlDraft?.(PG_LOCK_BLOCKING_SQL)}>
                    插入锁等待与阻塞链 SQL 草稿
                  </Button>
                </Space>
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
                <Input.TextArea rows={4} value={explainSpec.sql} readOnly />
                <Button type="primary" onClick={() => onInsertSqlDraft?.(explainSpec.sql)}>
                  插入执行计划草稿（不自动执行）
                </Button>
              </Space>
            ),
          },
          {
            key: "remote-bind",
            label: <span><TerminalSquare size={13} /> 远程运维关联 (D2)</span>,
            children: (
              <Space direction="vertical" style={{ width: "100%" }} size={10}>
                <Tag color="blue">当前项目隔离域：{projectId} · 连接：{connectionName}</Tag>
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
                  placeholder="粘贴 SQL 报错或问题摘要（自动脱敏后再发送）"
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
            label: <span><GitBranch size={13} /> 工作流说明 (D4)</span>,
            children: (
              <Alert
                type="info"
                showIcon
                message="可复用工作流已集成至 Spatial Harness"
                description="修改上游步骤参数时自动使下游旧结果失效并要求重新审批；失败时保留已完成步骤，且对已提交写入批次强制阻止重复写入。"
              />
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
                <Checkbox checked={exportSel.includeLayouts} onChange={(e) => setExportSel((s) => ({ ...s, includeLayouts: e.target.checked }))}>
                  项目布局偏好
                </Checkbox>
                <Checkbox checked={exportSel.includeSqlTemplates} onChange={(e) => setExportSel((s) => ({ ...s, includeSqlTemplates: e.target.checked }))}>
                  参数化 SQL 模板（敏感参数已脱敏）
                </Checkbox>
                <Checkbox checked={exportSel.includeExchangeProfiles} onChange={(e) => setExportSel((s) => ({ ...s, includeExchangeProfiles: e.target.checked }))}>
                  GIS 交换方案（不含本地历史路径）
                </Checkbox>
                <Checkbox checked={exportSel.includeSpatialQaRules} onChange={(e) => setExportSel((s) => ({ ...s, includeSpatialQaRules: e.target.checked }))}>
                  空间质检规则集
                </Checkbox>
                <Button type="primary" icon={<Copy size={13} />} onClick={() => void handleExportTeamV2()}>
                  生成并复制脱敏配置包 v2
                </Button>
              </Space>
            ),
          },
        ]}
      />
    </Drawer>
  );
}

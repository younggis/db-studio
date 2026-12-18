import { useEffect, useRef, useState } from "react";
import { Alert, Button, Modal, Space, Tabs, Tag, Typography, message } from "antd";
import { Download, FileUp, ShieldCheck, Stethoscope, Trash2 } from "lucide-react";
import {
  ENVIRONMENT_META,
  clearAuditLogs,
  loadAuditLogs,
  subscribeAuditLogs,
  type AuditLogEntry,
} from "./production-safety";
import {
  applySanitizedTeamBundle,
  buildSanitizedDiagnosticsReport,
  buildSanitizedTeamBundle,
  type SanitizedDiagnosticsReport,
} from "./team-bundle";

function downloadJson(filename: string, data: unknown): void {
  const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 2_000);
}

export default function TeamDiagnosticsModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [auditLogs, setAuditLogs] = useState<AuditLogEntry[]>([]);
  const [diag, setDiag] = useState<SanitizedDiagnosticsReport | null>(null);
  const [busy, setBusy] = useState(false);
  const importInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setAuditLogs(loadAuditLogs());
    void buildSanitizedDiagnosticsReport().then(setDiag).catch(() => undefined);
    return subscribeAuditLogs(() => setAuditLogs(loadAuditLogs()));
  }, [open]);

  const handleExportBundle = async () => {
    setBusy(true);
    try {
      const bundle = await buildSanitizedTeamBundle();
      downloadJson(`db-studio-team-bundle-${Date.now()}.json`, bundle);
      message.success(`已导出脱敏团队配置包（${bundle.connections.length} 个连接摘要 + 安全标签 + 底图 + 模板）`);
    } catch (error) {
      message.error(error instanceof Error ? error.message : "导出配置包失败");
    } finally {
      setBusy(false);
    }
  };

  const handleImportBundleFile = async (file: File | undefined) => {
    if (!file) return;
    try {
      const text = await file.text();
      const summary = applySanitizedTeamBundle(text);
      message.success(
        `导入完成：已同步 ${summary.importedSafetyCount} 条连接安全标签${summary.importedBasemaps ? "及底图配置" : ""}（含 ${summary.connectionCount} 条连接元数据）`,
      );
    } catch (error) {
      message.error(error instanceof Error ? error.message : "导入配置包失败");
    }
  };

  const handleExportDiagnostics = async () => {
    setBusy(true);
    try {
      const report = await buildSanitizedDiagnosticsReport();
      setDiag(report);
      downloadJson(`db-studio-diagnostics-${Date.now()}.json`, report);
      message.success("已导出脱敏诊断包，可直接附在 Issue 或运维工单中");
    } catch (error) {
      message.error(error instanceof Error ? error.message : "生成诊断包失败");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title="安全审计 · 团队配置 · 一键诊断"
      open={open}
      onCancel={onClose}
      footer={null}
      width={720}
      centered
      destroyOnHidden
    >
      <input
        ref={importInputRef}
        type="file"
        accept=".json"
        style={{ display: "none" }}
        onChange={(event) => {
          void handleImportBundleFile(event.target.files?.[0]);
          event.target.value = "";
        }}
      />
      <Tabs
        items={[
          {
            key: "audit",
            label: (
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <ShieldCheck size={14} />
                操作审计日志 ({auditLogs.length})
              </span>
            ),
            children: (
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                  <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                    记录本机 SQL 执行、只读拦截、高危确认取消等操作（最近 500 条）。
                  </Typography.Text>
                  <Space size={6}>
                    <Button
                      size="small"
                      icon={<Download size={12} />}
                      disabled={auditLogs.length === 0}
                      onClick={() => downloadJson(`db-studio-audit-${Date.now()}.json`, auditLogs)}
                    >
                      导出 JSON
                    </Button>
                    <Button
                      size="small"
                      danger
                      icon={<Trash2 size={12} />}
                      disabled={auditLogs.length === 0}
                      onClick={() => {
                        clearAuditLogs();
                        message.info("已清空本机审计日志");
                      }}
                    >
                      清空
                    </Button>
                  </Space>
                </div>
                <div style={{ maxHeight: 340, overflowY: "auto", display: "flex", flexDirection: "column", gap: 6 }}>
                  {auditLogs.length === 0 ? (
                    <Typography.Text type="secondary" style={{ fontSize: 12, padding: 12 }}>
                      暂无审计记录。执行 SQL 或触发安全拦截后会自动记录在此。
                    </Typography.Text>
                  ) : auditLogs.map((entry) => (
                    <div
                      key={entry.id}
                      style={{
                        padding: "8px 10px",
                        borderRadius: 6,
                        border: "1px solid #e2e7e1",
                        background: "#fafbf9",
                        fontSize: 12,
                      }}
                    >
                      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
                        <Space size={6}>
                          <Tag color={entry.status === "success" ? "green" : entry.status === "blocked" ? "orange" : "red"} style={{ marginInlineEnd: 0 }}>
                            {entry.status === "success" ? "成功" : entry.status === "blocked" ? "已拦截" : "失败"}
                          </Tag>
                          {entry.environment && entry.environment !== "default" ? (
                            <Tag color={ENVIRONMENT_META[entry.environment].color} style={{ marginInlineEnd: 0 }}>
                              {ENVIRONMENT_META[entry.environment].label}
                            </Tag>
                          ) : null}
                          <b>{entry.action}</b>
                          {entry.connectionName ? <Typography.Text type="secondary">· {entry.connectionName}</Typography.Text> : null}
                        </Space>
                        <Typography.Text type="secondary" style={{ fontSize: 11 }}>
                          {new Date(entry.timestamp).toLocaleString("zh-CN", { hour12: false })}
                        </Typography.Text>
                      </div>
                      <div style={{ marginTop: 4, color: "#475569", fontFamily: "monospace", fontSize: 11, wordBreak: "break-all" }}>
                        {entry.summary}
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            ),
          },
          {
            key: "team",
            label: "团队配置分享（脱敏）",
            children: (
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                <Alert
                  type="info"
                  showIcon
                  message="分享包自动脱敏，绝不包含任何数据库密码、SSH 私钥、连接 URI 或大模型 API Key。"
                  description="包含：数据库连接端点清单、生产/测试环境安全标签、自定义底图配置以及 GIS AI 流水线模板摘要，适合团队内快速同步工作区规范。"
                />
                <Space size={10}>
                  <Button type="primary" icon={<Download size={14} />} loading={busy} onClick={() => void handleExportBundle()}>
                    导出脱敏团队配置包
                  </Button>
                  <Button icon={<FileUp size={14} />} onClick={() => importInputRef.current?.click()}>
                    导入团队配置包
                  </Button>
                </Space>
              </div>
            ),
          },
          {
            key: "diagnostics",
            label: (
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <Stethoscope size={14} />
                一键诊断包
              </span>
            ),
            children: (
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                <Alert
                  type="info"
                  showIcon
                  message="导出当前运行环境、GDAL / SpatiaLite / GEOS 状态、插件开关与最近审计摘要（全程脱敏）。"
                />
                {diag ? (
                  <pre style={{ margin: 0, padding: 10, borderRadius: 6, background: "#f8fafc", border: "1px solid #e2e8f0", maxHeight: 240, overflow: "auto", fontSize: 11 }}>
                    {JSON.stringify(diag, null, 2)}
                  </pre>
                ) : null}
                <div>
                  <Button type="primary" icon={<Download size={14} />} loading={busy} onClick={() => void handleExportDiagnostics()}>
                    导出脱敏诊断包 (.json)
                  </Button>
                </div>
              </div>
            ),
          },
        ]}
      />
    </Modal>
  );
}

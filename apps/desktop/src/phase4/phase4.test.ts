import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  buildMonitoringSnapshot,
  buildPgExplainSql,
  createPanelPoller,
} from "./db-monitoring";
import {
  buildConnectionFailureContext,
  getRemoteOpsBinding,
  saveRemoteOpsBinding,
} from "./remote-ops-binding";
import { buildContextAiPreview } from "./contextual-ai";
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
} from "./team-config-v2";

const memoryStorage = new Map<string, string>();
Object.defineProperty(globalThis, "localStorage", {
  value: {
    getItem: (k: string) => memoryStorage.get(k) ?? null,
    setItem: (k: string, v: string) => { memoryStorage.set(k, v); },
    removeItem: (k: string) => { memoryStorage.delete(k); },
    clear: () => { memoryStorage.clear(); },
  },
  configurable: true,
});

describe("Phase 4 — D1 Database Monitoring", () => {
  it("distinguishes static vs actual EXPLAIN, never fakes 0 on permission denied, and stops polling", () => {
    const est = buildPgExplainSql("SELECT 1;", "static-estimate");
    expect(est.sql).toBe("EXPLAIN (FORMAT JSON) SELECT 1");
    expect(est.warning).toBeUndefined();

    const act = buildPgExplainSql("SELECT 1;", "actual-execution");
    expect(act.sql).toContain("ANALYZE");
    expect(act.warning).toBeDefined();

    const denied = buildMonitoringSnapshot({
      dataSource: "pg_stat_activity",
      errorMessage: "ERROR: permission denied for view pg_stat_activity",
    });
    expect(denied.permissionStatus).toBe("insufficient-privilege");
    expect(denied.items).toBeNull(); // NEVER [] or 0

    const poller = createPanelPoller(vi.fn(), 2000);
    poller.start();
    expect(poller.isRunning()).toBe(true);
    poller.stop();
    expect(poller.isRunning()).toBe(false);
  });
});

describe("Phase 4 — D2 Remote Ops Binding", () => {
  beforeEach(() => memoryStorage.clear());

  it("isolates bindings per project and builds sanitized failure diagnostic context", () => {
    saveRemoteOpsBinding({
      projectId: "proj-prod",
      connectionId: "c1",
      sshHostId: "ssh-prod-1",
      sshLabel: "prod-pg-01",
      remoteDirectory: "/var/log/pg",
      diagHost: "10.10.1.5",
      diagPort: 5432,
    });

    // Switching to another project MUST NOT leak prod host
    expect(getRemoteOpsBinding("proj-dev", "c1")).toBeNull();

    const ctx = buildConnectionFailureContext({
      projectId: "proj-prod",
      connectionId: "c1",
      fallbackHost: "127.0.0.1",
      fallbackPort: 5432,
      errorMessage: "connect postgres://ops:mysecret@10.10.1.5:5432/db timeout",
    });
    expect(ctx.host).toBe("10.10.1.5");
    expect(ctx.sanitizedError).not.toContain("mysecret");
    expect(ctx.terminalConfirmationText).toContain("prod-pg-01");
  });
});

describe("Phase 4 — D3 Contextual AI", () => {
  it("sanitizes secrets, omits full business data by default, and provides offline local diagnostics", () => {
    const preview = buildContextAiPreview({
      entrypoint: "sql-error",
      engine: "postgres",
      sql: "SELECT * FROM roads WHERE password='secret'",
      errorMessage: "ERROR: Operation on mixed SRID geometries",
      sampleRows: [{ id: 1, citizen_phone: "13800000000" }],
    });
    expect(preview.omittedBusinessData).toBe(true);
    expect(preview.sanitizedPayload).not.toContain("13800000000");
    expect(preview.insertAsDraftOnly).toBe(true);
    expect(preview.localDiagnostics.some((d) => d.includes("ST_Transform"))).toBe(true);
  });
});

describe("Phase 4 — D4 Reusable Workflows", () => {
  it("invalidates downstream steps on upstream edit, requires re-approval, and prevents duplicate writes", () => {
    const wf: ReusableWorkflowState = {
      workflowId: "wf-1",
      name: "道路治理工作流",
      approvedStepIds: ["s2", "s3"],
      steps: [
        { stepId: "s1", title: "质检", toolName: "check", riskLevel: "L1", isWriteStep: false, dependsOn: [], params: { tol: 0.1 }, status: "completed", outputSummary: "ok" },
        { stepId: "s2", title: "修复", toolName: "fix", riskLevel: "L2", isWriteStep: false, dependsOn: ["s1"], params: {}, status: "completed", outputSummary: "fixed" },
        { stepId: "s3", title: "写入库", toolName: "write", riskLevel: "L3", isWriteStep: true, dependsOn: ["s2"], params: {}, status: "completed", committedWriteBatchId: "batch-001" },
      ],
    };

    // Guard blocks duplicate write even before edit
    expect(canExecuteWorkflowStep(wf, "s3").allowed).toBe(false);

    // Updating s1 invalidates s2 & s3 and clears their approvals
    const updated = updateWorkflowStepParams(wf, "s1", { tol: 0.01 });
    expect(updated.steps[1]?.status).toBe("stale");
    expect(updated.steps[2]?.status).toBe("stale");
    expect(updated.approvedStepIds).toEqual([]);
    expect(canExecuteWorkflowStep(updated, "s2").allowed).toBe(false);

    // Failure on s2 preserves s1 completed
    const afterFail = markWorkflowStepFailed(wf, "s2", "timeout");
    expect(afterFail.steps[0]?.status).toBe("completed");
    expect(afterFail.steps[1]?.status).toBe("failed");
  });
});

describe("Phase 4 — D5 Team Config Package v2", () => {
  it("strips sensitive params and local paths on export and previews conflicts on import", () => {
    const bundle = exportTeamConfigV2(
      {
        parameterizedSqlTemplates: [{
          id: "tpl-1",
          name: "模板1",
          description: "来自 C:\\Users\\alice\\secret\\demo.sql",
          sql: "SELECT :api_token",
          params: [{ name: "api_token", type: "string", defaultValue: "tok-123" }],
          updatedAt: 1,
        }],
        gisExchangeProfiles: [{
          id: "gxp-1",
          name: "道路方案",
          encoding: "UTF-8",
          writeStrategy: "append",
          targetConnectionId: "c1",
          targetTable: "public.roads",
          geomColumn: "geom",
          checkGeometry: true,
          fixInvalidGeometry: true,
          createSpatialIndex: true,
          fieldMappings: [],
          history: [{ at: 1, sourcePath: "C:\\Users\\alice\\roads.shp", targetConnectionId: "c1", targetTable: "public.roads", status: "succeeded" }],
          updatedAt: 1,
        }],
      },
      { includeLayouts: false, includeSqlTemplates: true, includeExchangeProfiles: true, includeSpatialQaRules: false },
    );

    const json = JSON.stringify(bundle);
    expect(json).not.toContain("tok-123");
    expect(json).not.toContain("C:\\\\Users\\\\alice");
    expect(json).not.toContain("roads.shp");

    const preview = previewTeamConfigImport(bundle, {
      templateIds: ["tpl-1"],
      exchangeProfileIds: [],
      qaRuleIds: [],
    });
    expect(preview.compatible).toBe(true);
    expect(preview.conflicts).toHaveLength(1);

    const merged = mergeIncomingByStrategy(
      [{ id: "tpl-1", name: "旧模板" }],
      [{ id: "tpl-1", name: "新模板" }],
      "rename",
    );
    expect(merged).toHaveLength(2);
  });
});

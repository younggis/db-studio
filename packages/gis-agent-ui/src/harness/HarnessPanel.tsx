import React, { useEffect, useReducer, useState } from "react";
import type { PlanDraft, ResourceView, TaskMode } from "./protocol.generated";
import { createInitialHarnessV2State, harnessV2Reducer } from "./state";
import type { HarnessV2Transport } from "./transport";

export interface HarnessPanelProps {
  transport: HarnessV2Transport;
  onSelectLocalFile?: () => Promise<string | null>;
}

export const HarnessPanel: React.FC<HarnessPanelProps> = ({
  transport,
  onSelectLocalFile,
}) => {
  const [state, dispatch] = useReducer(
    harnessV2Reducer,
    undefined,
    createInitialHarnessV2State,
  );
  const [boundFile, setBoundFile] = useState<ResourceView | null>(null);
  const [cmdCounter, setCmdCounter] = useState(1);

  useEffect(() => {
    let cancelled = false;
    transport
      .capabilities()
      .then((caps) => {
        if (!cancelled) dispatch({ type: "SET_CAPABILITIES", capabilities: caps });
      })
      .catch((err) => {
        if (!cancelled) {
          dispatch({
            type: "SET_ERROR",
            error: {
              code: "INTERNAL_ERROR",
              message: String(err?.message ?? err),
              retryable: true,
            },
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [transport]);

  const handleBindFile = async () => {
    if (!onSelectLocalFile) return;
    const selected = await onSelectLocalFile();
    if (!selected) return;
    dispatch({ type: "SET_LOADING", loading: true });
    try {
      const { resource } = await transport.bindFile(selected, "file");
      setBoundFile(resource);
      dispatch({ type: "SET_LOADING", loading: false });
    } catch (err: any) {
      dispatch({
        type: "SET_ERROR",
        error: {
          code: "SCOPE_DENIED",
          message: String(err?.message ?? err),
          retryable: false,
        },
      });
    }
  };

  const handleRunStationsQa = async () => {
    if (!boundFile) return;
    dispatch({ type: "SET_LOADING", loading: true });
    const draft: PlanDraft = {
      protocolVersion: 2,
      mode: "general",
      slots: { stations: { kind: "file", required: true } },
      steps: [
        {
          id: "read",
          tool: "table_read",
          toolVersion: 1,
          inputs: { source: [{ slot: "stations" }] },
          params: { format: "csv", encoding: "utf-8", textColumns: ["station_id"] },
        },
        {
          id: "profile",
          tool: "table_profile",
          toolVersion: 1,
          inputs: { table: [{ stepId: "read", port: "table" }] },
          params: {},
        },
        {
          id: "check",
          tool: "verify_assert",
          toolVersion: 1,
          inputs: { profile: [{ stepId: "profile", port: "profile" }] },
          params: {
            checks: [
              { metric: "rowCount", op: "gt", value: 0, severity: "error" },
            ],
          },
        },
        {
          id: "report",
          tool: "doc_create_html",
          toolVersion: 1,
          inputs: {
            profile: [{ stepId: "profile", port: "profile" }],
            checks: [{ stepId: "check", port: "verification" }],
          },
          params: { title: `${boundFile.label} 质检报告` },
        },
        {
          id: "deliver",
          tool: "artifact_package",
          toolVersion: 1,
          inputs: {
            items: [
              { stepId: "report", port: "report" },
              { stepId: "check", port: "verification" },
            ],
          },
          params: { format: "zip" },
        },
      ],
    };
    try {
      const snap = await transport.prepare(
        draft,
        { stations: boundFile.id },
        state.capabilities?.catalogRevision,
      );
      dispatch({ type: "SET_SNAPSHOT", snapshot: snap });
      const cid = `cmd-${Date.now()}-${cmdCounter}`;
      setCmdCounter((c) => c + 1);
      const res = await transport.command({
        protocolVersion: 2,
        runId: snap.runId,
        expectedRevision: snap.revision,
        commandId: cid,
        command: { type: "start" },
      });
      if (res.snapshot) {
        dispatch({ type: "SET_SNAPSHOT", snapshot: res.snapshot });
      }
    } catch (err: any) {
      dispatch({
        type: "SET_ERROR",
        error: {
          code: "INVALID_PARAMS",
          message: String(err?.message ?? err),
          retryable: false,
        },
      });
    }
  };

  const sendControl = async (
    command:
      | { type: "approve"; checkpointId: string }
      | { type: "reject"; checkpointId: string }
      | { type: "pause" }
      | { type: "resume" }
      | { type: "cancel" },
  ) => {
    if (!state.activeRun) return;
    const cid = `cmd-${Date.now()}-${cmdCounter}`;
    setCmdCounter((c) => c + 1);
    dispatch({ type: "SET_LOADING", loading: true });
    try {
      const res = await transport.command({
        protocolVersion: 2,
        runId: state.activeRun.runId,
        expectedRevision: state.activeRun.revision,
        commandId: cid,
        command,
      });
      if (res.snapshot) {
        dispatch({ type: "SET_SNAPSHOT", snapshot: res.snapshot });
      } else {
        const fresh = await transport.snapshot(state.activeRun.runId);
        dispatch({ type: "SET_SNAPSHOT", snapshot: fresh });
      }
    } catch (err: any) {
      dispatch({
        type: "SET_ERROR",
        error: {
          code: "STALE_REVISION",
          message: String(err?.message ?? err),
          retryable: true,
        },
      });
    }
  };

  const modes: TaskMode[] = ["general", "spatial", "hybrid"];

  return (
    <div className="harness-v2-panel" style={{ padding: 12, display: "flex", flexDirection: "column", gap: 10 }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
        <strong>Spatial Harness V2 (Protocol v2)</strong>
        <div style={{ display: "flex", gap: 6 }}>
          {modes.map((m) => (
            <button
              key={m}
              type="button"
              onClick={() => dispatch({ type: "SET_MODE", mode: m })}
              style={{
                padding: "2px 8px",
                fontWeight: state.mode === m ? 700 : 400,
              }}
            >
              {m}
            </button>
          ))}
        </div>
      </div>

      {state.capabilities && (
        <div style={{ fontSize: 12, opacity: 0.85 }}>
          Runtime {state.capabilities.runtimeVersion} · Tools: {state.capabilities.tools.length} ·
          Limits: max {state.capabilities.limits.maxSteps} steps
        </div>
      )}

      {state.error && (
        <div style={{ color: "#b91c1c", fontSize: 12 }}>
          [{state.error.code}] {state.error.message}
        </div>
      )}

      <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
        {onSelectLocalFile && (
          <button type="button" onClick={handleBindFile} disabled={state.loading}>
            绑定 CSV 文件（零图层）
          </button>
        )}
        {boundFile && (
          <span style={{ fontSize: 12 }}>
            已绑定: {boundFile.label} ({boundFile.id})
          </span>
        )}
        <button
          type="button"
          onClick={handleRunStationsQa}
          disabled={!boundFile || state.loading}
        >
          执行台账质检工作流
        </button>
      </div>

      {state.activeRun && (
        <div style={{ border: "1px solid #cbd5e1", borderRadius: 6, padding: 10 }}>
          <div style={{ display: "flex", justifyContent: "space-between", marginBottom: 6 }}>
            <span>
              Run <code>{state.activeRun.runId}</code> · rev {state.activeRun.revision} ·{" "}
              <strong>{state.activeRun.status}</strong>
            </span>
            <div style={{ display: "flex", gap: 6 }}>
              {state.activeRun.status === "running" && (
                <button type="button" onClick={() => sendControl({ type: "pause" })}>
                  暂停
                </button>
              )}
              {state.activeRun.status === "paused" && (
                <button type="button" onClick={() => sendControl({ type: "resume" })}>
                  继续
                </button>
              )}
              {!["succeeded", "failed", "cancelled"].includes(state.activeRun.status) && (
                <button type="button" onClick={() => sendControl({ type: "cancel" })}>
                  取消
                </button>
              )}
            </div>
          </div>

          {state.activeRun.pendingCheckpoint &&
            !state.activeRun.pendingCheckpoint.consumed && (
              <div style={{ background: "#fef3c7", padding: 8, borderRadius: 4, marginBottom: 8 }}>
                <div>
                  待审批 [{state.activeRun.pendingCheckpoint.risk}]:{" "}
                  {state.activeRun.pendingCheckpoint.summary}
                </div>
                <div style={{ display: "flex", gap: 6, marginTop: 6 }}>
                  <button
                    type="button"
                    onClick={() =>
                      sendControl({
                        type: "approve",
                        checkpointId: state.activeRun!.pendingCheckpoint!.id,
                      })
                    }
                  >
                    批准继续
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      sendControl({
                        type: "reject",
                        checkpointId: state.activeRun!.pendingCheckpoint!.id,
                      })
                    }
                  >
                    拒绝并取消
                  </button>
                </div>
              </div>
            )}

          <ul style={{ margin: 0, paddingLeft: 18, fontSize: 12 }}>
            {state.activeRun.steps.map((s) => (
              <li key={s.stepId}>
                <code>{s.stepId}</code> ({s.tool}) — <strong>{s.status}</strong>
                {s.summary ? ` · ${s.summary}` : ""}
              </li>
            ))}
          </ul>

          {state.activeRun.resources.length > 0 && (
            <div style={{ marginTop: 8, fontSize: 12 }}>
              <strong>已提交成果：</strong>
              {state.activeRun.resources.map((r) => (
                <span key={r.id} style={{ marginRight: 8 }}>
                  [{r.kind}] {r.label}
                </span>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
};

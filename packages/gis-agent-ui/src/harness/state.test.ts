import { describe, expect, it } from "vitest";
import { createInitialHarnessV2State, harnessV2Reducer } from "./state";
import type { HarnessEvent, RunSnapshot } from "./protocol.generated";

function makeSnapshot(overrides: Partial<RunSnapshot> = {}): RunSnapshot {
  return {
    protocolVersion: 2,
    runId: "run-1",
    owner: "user-1",
    revision: 2,
    planVersion: 1,
    mode: "general",
    status: "running",
    lastSeq: 2,
    steps: [
      {
        stepId: "read",
        tool: "table_read",
        toolVersion: 1,
        status: "running",
        risk: "L2",
        outputs: {},
      },
    ],
    resources: [],
    ...overrides,
  };
}

describe("harnessV2Reducer (T07)", () => {
  it("deduplicates repeated events, ignores other runs, and flags sequence gaps", () => {
    let state = createInitialHarnessV2State();
    state = harnessV2Reducer(state, { type: "SET_SNAPSHOT", snapshot: makeSnapshot() });
    expect(state.lastSeq).toBe(2);
    expect(state.needsResync).toBe(false);

    const evs: HarnessEvent[] = [
      // Stale run event -> ignored
      {
        protocolVersion: 2,
        runId: "run-old",
        revision: 9,
        seq: 3,
        type: "runStateChanged",
        payload: { status: "failed" },
      },
      // Duplicate seq 2 -> ignored
      {
        protocolVersion: 2,
        runId: "run-1",
        revision: 2,
        seq: 2,
        type: "stepStarted",
        stepId: "read",
        payload: {},
      },
      // Valid seq 3
      {
        protocolVersion: 2,
        runId: "run-1",
        revision: 3,
        seq: 3,
        type: "artifactCommitted",
        stepId: "read",
        payload: {},
      },
      // Gap: seq 5 (missing seq 4) -> sets needsResync
      {
        protocolVersion: 2,
        runId: "run-1",
        revision: 5,
        seq: 5,
        type: "runStateChanged",
        payload: { status: "cancelled" },
      },
    ];

    state = harnessV2Reducer(state, {
      type: "APPLY_EVENTS",
      runId: "run-1",
      events: evs,
    });

    expect(state.events.map((e) => e.seq)).toEqual([3, 5]);
    expect(state.lastSeq).toBe(5);
    expect(state.needsResync).toBe(true);
    expect(state.activeRun?.status).toBe("cancelled");

    // Resync via fresher snapshot clears needsResync
    state = harnessV2Reducer(state, {
      type: "SET_SNAPSHOT",
      snapshot: makeSnapshot({ revision: 6, lastSeq: 5, status: "cancelled" }),
    });
    expect(state.needsResync).toBe(false);
    expect(state.activeRun?.revision).toBe(6);

    // Stale snapshot with lower revision is ignored
    state = harnessV2Reducer(state, {
      type: "SET_SNAPSHOT",
      snapshot: makeSnapshot({ revision: 4, lastSeq: 4, status: "running" }),
    });
    expect(state.activeRun?.revision).toBe(6);
    expect(state.activeRun?.status).toBe("cancelled");
  });
});

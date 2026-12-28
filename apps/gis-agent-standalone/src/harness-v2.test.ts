import { existsSync } from "node:fs";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { createStandaloneGisAgentServer, type StandaloneServerHandle } from "./server.js";

const cliBin = path.resolve(
  import.meta.dirname,
  "../../../crates/target/debug/spatial-harness.exe",
);
const stationsPlanPath = path.resolve(
  import.meta.dirname,
  "../../../tests/spatial-harness-eval/fixtures/v2/stations.plan.json",
);
const stationsCsvPath = path.resolve(
  import.meta.dirname,
  "../../../tests/spatial-harness-eval/fixtures/v2/stations.csv",
);

const servers: StandaloneServerHandle[] = [];
const dirs: string[] = [];

afterEach(async () => {
  while (servers.length) {
    await servers.pop()!.close();
  }
  while (dirs.length) {
    await fs.rm(dirs.pop()!, { recursive: true, force: true });
  }
});

describe("Standalone Web Spatial Harness V2 HTTP API (T08)", () => {
  it("returns 503 when runtime binary or execution flag is disabled", async () => {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), "hv2-web-disabled-"));
    dirs.push(dir);
    const srv = await createStandaloneGisAgentServer({
      host: "127.0.0.1",
      port: 0,
      dataDirectory: dir,
      env: {},
    });
    servers.push(srv);

    const caps = await fetch(`${srv.url}/api/harness/v2/capabilities`);
    expect(caps.status).toBe(503);
    const body = (await caps.json()) as any;
    expect(body.error.code).toBe("TOOL_UNAVAILABLE");
  });

  it.skipIf(!existsSync(cliBin))(
    "runs zero-layer stations workflow, enforces session isolation and revision checks, and downloads ZIP",
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "hv2-web-e2e-"));
      dirs.push(dir);
      const srv = await createStandaloneGisAgentServer({
        host: "127.0.0.1",
        port: 0,
        dataDirectory: dir,
        env: {
          GIS_AGENT_RUNTIME_BIN: cliBin,
          GIS_AGENT_V2_EXEC: "1",
        },
      });
      servers.push(srv);

      const hA = {
        "content-type": "application/json",
        "x-harness-session": "sess-alice",
      };
      const hB = {
        "content-type": "application/json",
        "x-harness-session": "sess-bob",
      };

      // 1. Capabilities
      const capsResp = await fetch(`${srv.url}/api/harness/v2/capabilities`, { headers: hA });
      expect(capsResp.status).toBe(200);
      const caps = (await capsResp.json()) as any;
      expect(caps.protocolVersion).toBe(2);

      // 2. Upload & bind stations.csv
      const csvText = await fs.readFile(stationsCsvPath, "utf8");
      const bindResp = await fetch(`${srv.url}/api/harness/v2/resources`, {
        method: "POST",
        headers: hA,
        body: JSON.stringify({ filename: "stations.csv", content: csvText }),
      });
      expect(bindResp.status).toBe(200);
      const { resource } = (await bindResp.json()) as any;

      // 3. Prepare stations plan
      const draft = JSON.parse(await fs.readFile(stationsPlanPath, "utf8"));
      const prepResp = await fetch(`${srv.url}/api/harness/v2/runs`, {
        method: "POST",
        headers: hA,
        body: JSON.stringify({ draft, bindings: { stations: resource.id } }),
      });
      expect(prepResp.status).toBe(200);
      let snap = (await prepResp.json()) as any;
      const runId = snap.runId as string;

      // Cross-session isolation: sess-bob cannot view sess-alice's run
      const crossResp = await fetch(`${srv.url}/api/harness/v2/runs/${runId}`, { headers: hB });
      expect(crossResp.status).toBe(404);

      // Mismatched path/body runId -> 422
      const mismatchResp = await fetch(`${srv.url}/api/harness/v2/runs/${runId}/commands`, {
        method: "POST",
        headers: hA,
        body: JSON.stringify({
          protocolVersion: 2,
          runId: "other-run",
          expectedRevision: snap.revision,
          commandId: "cmd-bad",
          command: { type: "start" },
        }),
      });
      expect(mismatchResp.status).toBe(422);

      // Stale revision -> 409
      const staleResp = await fetch(`${srv.url}/api/harness/v2/runs/${runId}/commands`, {
        method: "POST",
        headers: hA,
        body: JSON.stringify({
          protocolVersion: 2,
          runId,
          expectedRevision: 999,
          commandId: "cmd-stale",
          command: { type: "start" },
        }),
      });
      expect(staleResp.status).toBe(409);

      // 4. Start & drive approvals to completion
      const startResp = await fetch(`${srv.url}/api/harness/v2/runs/${runId}/commands`, {
        method: "POST",
        headers: hA,
        body: JSON.stringify({
          protocolVersion: 2,
          runId,
          expectedRevision: snap.revision,
          commandId: "cmd-start",
          command: { type: "start" },
        }),
      });
      expect(startResp.status).toBe(200);
      snap = ((await startResp.json()) as any).snapshot;

      let step = 0;
      while (snap.status === "awaitingApproval") {
        step += 1;
        const appResp = await fetch(`${srv.url}/api/harness/v2/runs/${runId}/commands`, {
          method: "POST",
          headers: hA,
          body: JSON.stringify({
            protocolVersion: 2,
            runId,
            expectedRevision: snap.revision,
            commandId: `cmd-app-${step}`,
            command: { type: "approve", checkpointId: snap.pendingCheckpoint.id },
          }),
        });
        expect(appResp.status).toBe(200);
        snap = ((await appResp.json()) as any).snapshot;
      }
      expect(snap.status).toBe("succeeded");

      // 5. Download ZIP artifact
      const archive = snap.resources.find((r: any) => r.kind === "archive");
      expect(archive).toBeDefined();
      const dlResp = await fetch(
        `${srv.url}/api/harness/v2/runs/${runId}/artifacts/${archive.id}`,
        { headers: hA },
      );
      expect(dlResp.status).toBe(200);
      const buf = Buffer.from(await dlResp.arrayBuffer());
      // PKZIP magic bytes "PK\x03\x04"
      expect(buf[0]).toBe(0x50);
      expect(buf[1]).toBe(0x4b);
      expect(buf.length).toBeGreaterThan(100);
    },
  );
});

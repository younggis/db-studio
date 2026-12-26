import { mkdir, mkdtemp, readFile, rm, readdir, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { openModelConfig } from "./model-config.js";
import { createStandaloneGisAgentServer, type StandaloneServerHandle } from "./server.js";

describe("gis-agent-standalone HTTP+SSE server", () => {
  const handles: StandaloneServerHandle[] = [];
  const tempDirs: string[] = [];

  afterEach(async () => {
    while (handles.length > 0) {
      await handles.pop()!.close();
    }
    while (tempDirs.length > 0) {
      await rm(tempDirs.pop()!, { recursive: true, force: true });
    }
  });

  it("keeps the CLI job list opt-in and rejects cross-origin requests", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "gis-rust-jobs-"));
    tempDirs.push(dir);
    for (const enabled of [false, true]) {
      const env = enabled ? { GIS_AGENT_RUNTIME_BIN: path.join(dir, "missing.exe") } : {};
      const app = await createStandaloneGisAgentServer({ host: "127.0.0.1", port: 0, dataDirectory: dir, env });
      handles.push(app);
      expect(await fetch(app.url + "/api/runtime").then(r => r.json())).toMatchObject({ rustJobsEnabled: enabled });
      const url = app.url + "/api/rust/jobs";
      const headers = { "X-Harness-Jobs": "local" };
      expect((await fetch(url)).status).toBe(enabled ? 403 : 404);
      expect((await fetch(url, { headers: { ...headers, Origin: "https://other.invalid" } })).status).toBe(enabled ? 403 : 404);
      expect((await fetch(url, { headers })).status).toBe(enabled ? 503 : 404);
    }
  });

  it("restricts Web execution to explicitly enabled local GeoJSON tasks", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "gis-web-tasks-"));
    tempDirs.push(dir);
    const env = { GIS_AGENT_RUNTIME_BIN: path.join(dir, "missing.exe"), GIS_AGENT_WEB_EXECUTION: "1" };
    const app = await createStandaloneGisAgentServer({ host: "127.0.0.1", port: 0, dataDirectory: dir, env });
    handles.push(app);
    const url = app.url + "/api/rust/tasks";
    const headers = { "X-Harness-Jobs": "local", "Content-Type": "application/json" };
    expect((await fetch(url, { headers: { ...headers, Origin: "https://other.invalid" } })).status).toBe(403);
    for (const payload of [{ tool: "gis_convert" }, { tool: "gis_buffer", meters: -1 },
      { tool: "gis_calc_geometry", path: "arbitrary.geojson" }]) {
      expect((await fetch(url, { headers, method: "POST", body: JSON.stringify(payload) })).status).toBe(400);
    }
    expect((await fetch(url, { headers })).status).toBe(503);
  });

  it.skipIf(!process.env.HARNESS_TEST_BIN)("executes a real Rust task and rejects stale approvals", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "gis-rust-live-"));
    tempDirs.push(dir);
    const env = { GIS_AGENT_RUNTIME_BIN: process.env.HARNESS_TEST_BIN, GIS_AGENT_WEB_EXECUTION: "1" };
    const app = await createStandaloneGisAgentServer({ host: "127.0.0.1", port: 0, dataDirectory: dir, env });
    handles.push(app);
    const url = app.url + "/api/rust/tasks";
    const headers = { "X-Harness-Jobs": "local", "Content-Type": "application/json" };
    const post = (route: string, data: object) => fetch(url + route, { method: "POST", headers, body: JSON.stringify(data) });
    const geojson = { type: "FeatureCollection", features: [{ type: "Feature", properties: { id: 7 },
      geometry: { type: "Point", coordinates: [104, 30] } }] };
    const task = await (await post("", { geojson, tool: "gis_calc_geometry", filename: "input.geojson" })).json();
    expect(task).toMatchObject({ status: "waiting_approval", features: 1, name: "input.geojson" });
    const route = "/" + task.runId;
    expect((await post(route + "/approve", { ...task, checkpoint: "wrong" })).status).toBe(409);
    expect((await post(route + "/cancel", { revision: 0 })).status).toBe(409);
    expect(await (await post(route + "/approve", task)).json()).toMatchObject({ status: "completed", count: 1 });
    expect((await post(route + "/approve", task)).status).toBe(409);
    const data = await (await fetch(url + route + "/download", { headers })).json();
    expect(data.features[0].properties).toMatchObject({ id: 7, area_m2: 0 });
    const preview = await fetch(url + route + "/preview", { headers }).then(r => r.json());
    expect(preview).toMatchObject({ featureCount: 1, rows: [{ id: 7 }] });
    const done = await fetch(url + route, { headers }).then(r => r.json());
    expect((await post(route + "/remove", task)).status).toBe(409);
    expect((await post(route + "/remove", done)).status).toBe(200);
    expect(await fetch(url, { headers }).then(r => r.json())).toEqual({ jobs: [] });
    const buf = await (await post("", { geojson, tool: "gis_buffer", meters: 500 })).json();
    const bufRoute = "/" + buf.runId;
    const completed = await (await post(bufRoute + "/approve", buf)).json();
    expect(completed.status).toBe("completed");
    const jobsDir = path.join(dir, "web-runtime", "jobs");
    const dirs = (await readdir(jobsDir, { withFileTypes: true })).filter(e => e.isDirectory());
    expect(dirs).toHaveLength(1);
    const owned = path.join(jobsDir, dirs[0]!.name);
    const marker = path.join(owned, "keep.txt");
    await writeFile(marker, "keep");
    expect((await post(bufRoute + "/remove", completed)).status).toBe(200);
    expect(await readdir(owned)).toEqual(["keep.txt"]);
    expect(await fetch(app.url + "/api/rust/jobs", { headers }).then(r => r.json())).toEqual({ jobs: [] });
  }, 30000);

  it.skipIf(!process.env.HARNESS_TEST_BIN)("runs two-input overlays and keeps holes and partial differences", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "gis-pair-"));
    tempDirs.push(dir);
    const app = await createStandaloneGisAgentServer({ host: "127.0.0.1", port: 0, dataDirectory: dir,
      env: { GIS_AGENT_RUNTIME_BIN: process.env.HARNESS_TEST_BIN, GIS_AGENT_WEB_EXECUTION: "1" } });
    handles.push(app);
    const url = app.url + "/api/rust/tasks";
    const headers = { "X-Harness-Jobs": "local", "Content-Type": "application/json" };
    const post = (route: string, payload: object) => fetch(url + route, { method: "POST", headers, body: JSON.stringify(payload) });
    const layer = (...geometries: object[]) => ({ type: "FeatureCollection", features: geometries.map(geometry =>
      ({ type: "Feature", geometry, properties: { name: "demo" } })) });
    const square = (x: number) => [[x,0],[x+2,0],[x+2,2],[x,2],[x,0]];
    const geojson = layer({ type: "Polygon", coordinates: [square(0)] });
    expect((await post("", { tool: "gis_clip", geojson })).status).toBe(400);
    for (const tool of ["gis_difference","gis_intersect","gis_clip","gis_spatial_join"]) {
      const join = tool === "gis_spatial_join";
      const mask = layer({ type: "Polygon", coordinates: join ? [square(1),
        [[1.2,0.2],[1.2,0.8],[1.8,0.8],[1.8,0.2],[1.2,0.2]]] : [square(1)] });
      const points = layer(...Array.from({length: 15}, (_,i) => ({type:"Point", coordinates:[i ? 2 : 1.5,0.5]})));
      const job = await (await post("", { tool, mask, geojson: join ? points : geojson })).json();
      expect(job.status).toBe("waiting_approval");
      const route = "/" + job.runId;
      const done = await (await post(route + "/approve", job)).json();
      expect(done.status).toBe("completed");
      const output = await fetch(url + route + "/preview/T1", { headers }).then(r => r.json());
      if (join) {
        expect(output.rows).toHaveLength(10);
        const more = await fetch(url + route + "/preview/T1/100", { headers }).then(r => r.json());
        expect(more.rows).toHaveLength(15);
        expect((await fetch(url + route + "/preview/T1/99999", { headers })).status).toBe(404);
        expect(output.rows[0].join_name ?? null).toBeNull();
        expect(output.rows[1].join_name).toBe("demo");
      } else {
        const xs = output.geometries[0].coordinates[0].map((p:number[]) => p[0]);
        expect([Math.min(...xs), Math.max(...xs)]).toEqual(tool === "gis_difference" ? [0,1] : [1,2]);
      }
      expect((await post(route + "/remove", done)).status).toBe(200);
    }
    expect((await readdir(path.join(dir,"web-runtime"))).filter(f => f.endsWith(".geojson"))).toEqual([]);
  }, 60000);

  it.skipIf(!process.env.HARNESS_TEST_BIN)("validates model plans and gates every Rust step independently", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "gis-rust-plan-"));
    tempDirs.push(dir);
    const env = { GIS_AGENT_RUNTIME_BIN: process.env.HARNESS_TEST_BIN, GIS_AGENT_WEB_EXECUTION: "1" };
    const app = await createStandaloneGisAgentServer({
      host: "127.0.0.1", port: 0, dataDirectory: dir, env,
      modelClient: async ({ messages }) => {
        const input = JSON.stringify(messages);
        expect(input).not.toContain("private-marker");
        const steps = input.includes("unsafe")
          ? [{ tool: "gis_centroid" }, { tool: "gis_convert", outputPath: "no.gpkg" }]
          : [{ tool: "gis_buffer", meters: 120 }, { tool: "gis_centroid" }, { tool: "gis_calc_geometry" }];
        return { content: "", toolCalls: [{ id: "1", type: "function",
          function: { name: "plan_spatial_steps", arguments: JSON.stringify({ steps }) } }] };
      },
    });
    handles.push(app);
    const url = app.url + "/api/rust/tasks";
    const headers = { "X-Harness-Jobs": "local", "Content-Type": "application/json" };
    const post = (route: string, payload: object) => fetch(url + route, { method: "POST", headers, body: JSON.stringify(payload) });
    const geojson = { type: "FeatureCollection", features: [{ type: "Feature", properties: { label: "private-marker" },
      geometry: { type: "Point", coordinates: [104, 30] } }] };
    expect((await post("", { geojson, prompt: "unsafe" })).status).toBe(422);
    expect(await fetch(url, { headers }).then(r => r.json())).toEqual({ jobs: [] });
    const task = await (await post("", { geojson, prompt: "120 米缓冲，取质心并计算几何指标" })).json();
    expect(task).toMatchObject({ status: "waiting_approval", meters: 120 });
    const route = "/" + task.runId;
    let state = task;
    for (let i = 0; i < 3; i++) {
      expect(state.steps[i].current).toBe(true);
      state = await (await post(route + "/approve", state)).json();
      expect(state.steps[i].status).toBe("completed");
      expect((await post(route + "/approve", task)).status).toBe(409);
      const layer = await fetch(url + route + "/preview/T" + (i + 1), { headers }).then(r => r.json());
      expect(layer.geometries[0].type).toBe(i === 0 ? "Polygon" : "Point");
    }
    expect(state.status).toBe("completed");
    expect((await fetch(url + route + "/download/T1", { headers })).status).toBe(200);
    expect((await fetch(url + route + "/download/T9", { headers })).status).toBe(404);
    expect((await post(route + "/remove", state)).status).toBe(200);
    const manual = await (await post("", { geojson, steps: [{ tool: "gis_fix_geometry" }, { tool: "gis_convex_hull" }] })).json();
    expect(manual.steps).toHaveLength(2);
    const approved = await (await post("/" + manual.runId + "/approve", manual)).json();
    expect(approved.status).toBe("waiting_approval");
    const final = await (await post("/" + manual.runId + "/approve", approved)).json();
    expect(final.status).toBe("completed");

    const multi = { ...geojson, features: [{ ...geojson.features[0],
      geometry: { type: "MultiPoint", coordinates: [[1, 1], [2, 2]] } }] };
    for (const step of [{ tool: "gis_reproject", targetCrs: "invalid" },
      { tool: "gis_centroid", targetCrs: "EPSG:3857" }, { tool: "gis_reproject", meters: 1 }]) {
      expect((await post("", { geojson: multi, steps: [step] })).status).toBe(400);
    }
    let projected = await (await post("", { geojson: multi, steps: [
      { tool: "gis_multipart_to_singlepart" }, { tool: "gis_reproject", targetCrs: "EPSG:3857" }
    ] })).json();
    const base = "/" + projected.runId;
    projected = await (await post(base + "/approve", projected)).json();
    expect(projected.steps[1]).toMatchObject({ current: true, targetCrs: "EPSG:3857" });
    projected = await (await post(base + "/approve", projected)).json();
    expect(projected.status).toBe("completed");
    const output = await fetch(url + base + "/preview/T2", { headers }).then(r => r.json());
    expect(output.geometries).toHaveLength(2);
    expect(output.geometries[0].coordinates[0]).toBeCloseTo(111319.49, 1);
  }, 60000);

  it("does not mix provider keys and keeps the active settings after a failed save", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "gis-agent-config-"));
    tempDirs.push(dir);
    const file = path.join(dir, "config.json");
    const store = await openModelConfig(file, {
      GIS_AGENT_BASE_URL: "https://different.invalid/v1", OPENAI_API_KEY: "openai-only",
    });
    expect(store.current().apiKey).toBe("");
    const original = store.current();
    await mkdir(file);
    await expect(store.update({ model: "unsaved", apiKey: "never-published" })).rejects.toThrow();
    expect(store.current()).toEqual(original);
    await rm(file, { recursive: true });
    await Promise.all([store.update({ model: "new-model" }), store.update({ temperature: 0 })]);
    const reopened = await openModelConfig(file, {});
    expect(reopened.current()).toMatchObject({ model: "new-model", temperature: 0 });
  });

  it("keeps environment credentials off disk and scoped to their model endpoint", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "gis-agent-model-"));
    tempDirs.push(dir);
    const env = { GIS_AGENT_API_KEY: "test-env-secret", GIS_AGENT_TEMPERATURE: "0" };
    const start = async () => {
      const app = await createStandaloneGisAgentServer({ host: "127.0.0.1", port: 0, dataDirectory: dir, env });
      handles.push(app);
      return app.url + "/api/config";
    };
    const url = await start();
    const update = (patch: object) => fetch(url, {
      method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(patch),
    }).then(r => r.json());
    expect(await update({ model: "local-test" })).toMatchObject({ apiKeySet: true, temperature: 0 });
    expect(await readFile(path.join(dir, "config.json"), "utf8")).not.toContain(env.GIS_AGENT_API_KEY);
    expect(await update({ baseURL: "https://new.invalid/v1" })).toMatchObject({ apiKeySet: false });
    expect(await fetch(await start()).then(r => r.json())).toMatchObject({ apiKeySet: false });
  });

  it("serves health, runtime, config persistence, uploads, sessions, and SSE events", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "gis-agent-standalone-test-"));
    tempDirs.push(dir);
    const handle = await createStandaloneGisAgentServer({
      host: "127.0.0.1",
      port: 0,
      dataDirectory: dir,
      modelClient: async () => ({ content: "ok", toolCalls: [] }),
    });
    handles.push(handle);

    const health = await fetch(`${handle.url}/api/health`).then((r) => r.json()) as {
      ok: boolean;
      plugin: { id: string; toolCount: number };
    };
    expect(health.ok).toBe(true);
    expect(health.plugin.id).toBe("dbstudio.gis-agent.standalone");
    expect(health.plugin.toolCount).toBeGreaterThan(0);

    const runtime = await fetch(`${handle.url}/api/runtime`).then((r) => r.json()) as {
      available: boolean;
      spatialAnalysisMode: string;
    };
    expect(typeof runtime.available).toBe("boolean");
    expect(["full", "limited"]).toContain(runtime.spatialAnalysisMode);

    const updatedConfig = await fetch(`${handle.url}/api/config`, {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        baseURL: "https://example.invalid/v1",
        model: "qwen-test",
        apiKey: "sk-secret-test",
      }),
    }).then((r) => r.json()) as { baseURL: string; model: string; apiKeySet: boolean; apiKey?: string };
    expect(updatedConfig.baseURL).toBe("https://example.invalid/v1");
    expect(updatedConfig.model).toBe("qwen-test");
    expect(updatedConfig.apiKeySet).toBe(true);
    expect(updatedConfig.apiKey).toBeUndefined();

    const upload = await fetch(`${handle.url}/api/uploads`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        filename: "sample.geojson",
        contentBase64: Buffer.from(JSON.stringify({
          type: "FeatureCollection",
          features: [{
            type: "Feature",
            properties: { name: "p1" },
            geometry: { type: "Point", coordinates: [104.06, 30.67] },
          }],
        })).toString("base64"),
      }),
    }).then((r) => r.json()) as { path: string; filename: string };
    expect(upload.filename).toBe("sample.geojson");
    expect(upload.path).toContain("sample.geojson");

    const uploadGroup = "up-test-tab-group-1";
    const sidecarUploads = await Promise.all(["road.tab", "road.dat", "road.map", "road.id"].map(async (filename) =>
      fetch(`${handle.url}/api/uploads`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ filename, contentBase64: Buffer.from(`content-${filename}`).toString("base64"), uploadGroup }),
      }).then((r) => r.json()) as Promise<{ path: string }>));
    expect(new Set(sidecarUploads.map((item) => path.dirname(item.path))).size).toBe(1);
    expect(path.dirname(sidecarUploads[0]!.path)).not.toBe(path.dirname(upload.path));
    const invalidGroup = await fetch(`${handle.url}/api/uploads`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ filename: "bad.txt", contentBase64: "eA==", uploadGroup: "../bad" }),
    });
    expect(invalidGroup.status).toBe(400);

    const session = await fetch(`${handle.url}/api/sessions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({}),
    }).then((r) => r.json()) as { sessionId: string; engineId: string };
    expect(session.sessionId).toBeTruthy();
    expect(session.engineId).toBe("builtin-ts");

    // Standalone PostGIS connection CRUD & session authorization
    const savedConn = await fetch(`${handle.url}/api/connections`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        name: "Local PostGIS",
        host: "127.0.0.1",
        port: 5432,
        database: "gis",
        user: "postgres",
        password: "secret-db-password",
      }),
    }).then((r) => r.json()) as { id: string; name: string; passwordSet: boolean; password?: string };
    expect(savedConn.id).toBeTruthy();
    expect(savedConn.passwordSet).toBe(true);
    expect(savedConn.password).toBeUndefined();

    const connList = await fetch(`${handle.url}/api/connections`).then((r) => r.json()) as Array<{ id: string }>;
    expect(connList.some((c) => c.id === savedConn.id)).toBe(true);

    const authorized = await fetch(`${handle.url}/api/sessions/${encodeURIComponent(session.sessionId)}/connections`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ connectionId: savedConn.id, mode: "read_write", allowedSchemas: ["public"] }),
    }).then((r) => r.json()) as { scope: { authorizedConnections: Record<string, { mode: string }> } };
    expect(authorized.scope.authorizedConnections[savedConn.id]?.mode).toBe("read_write");

    const revoked = await fetch(
      `${handle.url}/api/sessions/${encodeURIComponent(session.sessionId)}/connections/${encodeURIComponent(savedConn.id)}`,
      { method: "DELETE" },
    ).then((r) => r.json()) as { scope: { authorizedConnections: Record<string, unknown> } };
    expect(revoked.scope.authorizedConnections[savedConn.id]).toBeUndefined();

    await fetch(`${handle.url}/api/connections/${encodeURIComponent(savedConn.id)}`, { method: "DELETE" });

    const sseController = new AbortController();
    const sseResponse = await fetch(`${handle.url}/api/events`, { signal: sseController.signal });
    expect(sseResponse.status).toBe(200);
    expect(sseResponse.headers.get("content-type")).toContain("text/event-stream");
    await sseResponse.body?.cancel().catch(() => undefined);
    sseController.abort();

    const closed = await fetch(`${handle.url}/api/sessions/${encodeURIComponent(session.sessionId)}`, {
      method: "DELETE",
    }).then((r) => r.json()) as { closed: boolean };
    expect(closed.closed).toBe(true);
  }, 20_000);
});

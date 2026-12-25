import { mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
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

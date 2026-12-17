import { EventEmitter } from "node:events";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import * as childProcess from "node:child_process";
import os from "node:os";
import path from "node:path";
import { PassThrough } from "node:stream";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GdalService, type GdalStructuredLog } from "./index.js";

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:child_process")>();
  return { ...actual, spawn: vi.fn() };
});

const temporaryDirectories: string[] = [];

afterEach(async () => {
  await Promise.all(temporaryDirectories.splice(0).map((directory) => rm(directory, { recursive: true, force: true })));
  vi.clearAllMocks();
});

async function gdalDirectory(): Promise<string> {
  const directory = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-cancel-log-"));
  temporaryDirectories.push(directory);
  const bin = path.join(directory, "bin");
  await mkdir(bin);
  await writeFile(path.join(bin, process.platform === "win32" ? "ogr2ogr.exe" : "ogr2ogr"), "");
  return bin;
}

function fakeChild(options: {
  onKill?: () => void;
  stderr?: string[];
} = {}): { child: EventEmitter & { stdout: PassThrough; stderr: PassThrough; kill: ReturnType<typeof vi.fn> } } {
  const child = new EventEmitter() as EventEmitter & {
    stdout: PassThrough;
    stderr: PassThrough;
    kill: ReturnType<typeof vi.fn>;
  };
  child.stdout = new PassThrough();
  child.stderr = new PassThrough();
  child.kill = vi.fn(() => {
    options.onKill?.();
    return true;
  });
  if (options.stderr) {
    void Promise.resolve().then(() => {
      for (const line of options.stderr!) child.stderr.write(line);
    });
  }
  return { child };
}

describe("GdalService structured logs and cancellation", () => {
  it("aborts a running ogr2ogr child process promptly and reports cancellation", async () => {
    const bin = await gdalDirectory();
    let killedAt = 0;
    const { child } = fakeChild({
      onKill: () => {
        killedAt = Date.now();
        setTimeout(() => child.emit("close", null, "SIGTERM"), 5);
      },
    });
    vi.mocked(childProcess.spawn).mockReturnValue(child as never);
    const logs: GdalStructuredLog[] = [];
    const service = new GdalService({ DBSTUDIO_GDAL_BIN: bin, PATH: "" }, { onLog: (entry) => logs.push(entry) });
    const controller = new AbortController();
    const startedAt = Date.now();
    const running = service.executeOgr2Ogr(
      ["-f", "GPKG", "out.gpkg", "in.geojson", "-progress"],
      { signal: controller.signal },
    );
    await new Promise((resolve) => setTimeout(resolve, 15));
    controller.abort();
    await expect(running).rejects.toThrow(/cancelled/i);
    expect(child.kill).toHaveBeenCalledTimes(1);
    expect(Date.now() - startedAt).toBeLessThan(2_000);
    expect(killedAt).toBeGreaterThan(0);
    expect(logs.some((entry) => entry.event === "ogr2ogr:done" && /cancelled/i.test(entry.text))).toBe(true);
  });

  it("emits sanitized command args and stderr lines with completion timing", async () => {
    const bin = await gdalDirectory();
    const { child } = fakeChild({
      stderr: ["Warning 1: field name truncated\n", "Warning 1: password=supersecret token=abc123 at postgresql://u:p@host/db\n"],
    });
    vi.mocked(childProcess.spawn).mockImplementation(((...args: unknown[]) => {
      const options = args[2] as { env?: NodeJS.ProcessEnv };
      void options;
      setTimeout(() => {
        child.stderr.end();
        child.stdout.end();
        child.emit("close", 0, null);
      }, 5);
      return child as never;
    }) as never);
    const logs: GdalStructuredLog[] = [];
    const service = new GdalService({ DBSTUDIO_GDAL_BIN: bin, PATH: "" }, { onLog: (entry) => logs.push(entry) });
    await service.executeOgr2Ogr([
      "-f", "GPKG", "out.gpkg", "in.geojson", "--config", "PGPASSWORD", "supersecret", "-where", "name = 'password=hidden'",
    ]);
    const start = logs.find((entry) => entry.event === "ogr2ogr:start");
    expect(start?.text).toContain("ogr2ogr");
    expect(start?.text).not.toContain("supersecret");
    expect(start?.text).toContain("[redacted]");
    const stderrLogs = logs.filter((entry) => entry.event === "ogr2ogr:stderr");
    expect(stderrLogs).toHaveLength(2);
    expect(stderrLogs[0]).toMatchObject({ level: "warn" });
    expect(stderrLogs[1]).toMatchObject({ level: "warn" });
    expect(stderrLogs.map((entry) => entry.text).join("\n")).not.toMatch(/supersecret|abc123|u:p/);
    const done = logs.find((entry) => entry.event === "ogr2ogr:done");
    expect(done?.level).toBe("info");
    expect(typeof done?.durationMs).toBe("number");
  });
});

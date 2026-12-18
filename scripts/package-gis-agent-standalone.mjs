import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { cp, mkdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const appDir = path.join(rootDir, "apps", "gis-agent-standalone");
const releaseDir = path.join(rootDir, "release-gis-agent");
const pkg = JSON.parse(readFileSync(path.join(appDir, "package.json"), "utf8"));
const version = pkg.version || "0.1.0";
const isWin = process.platform === "win32";
const pnpmCmd = isWin ? "pnpm.cmd" : "pnpm";

function run(cmd, args, cwd = rootDir) {
  console.log(`\n> ${cmd} ${args.join(" ")}`);
  const res = spawnSync(cmd, args, {
    cwd,
    stdio: "inherit",
    shell: isWin,
  });
  if (res.status !== 0) {
    process.exit(res.status ?? 1);
  }
}

function sha256File(filePath) {
  const hash = createHash("sha256");
  hash.update(readFileSync(filePath));
  return hash.digest("hex");
}

async function main() {
  console.log(`[package:gis-agent] Building @db-studio/gis-agent-standalone v${version}...`);
  run(pnpmCmd, ["--filter", "@db-studio/gis-agent-standalone...", "--sort", "run", "build"]);

  const stageDir = path.join(releaseDir, `db-studio-gis-agent-standalone-${version}`);
  await rm(stageDir, { recursive: true, force: true });
  await mkdir(releaseDir, { recursive: true });

  console.log(`[package:gis-agent] Deploying production bundle into ${stageDir}...`);
  run(pnpmCmd, [
    "--filter",
    "@db-studio/gis-agent-standalone",
    "deploy",
    "--prod",
    "--legacy",
    stageDir,
  ]);

  // Ensure built server & web dist artifacts are present in the deployed directory.
  const srcDist = path.join(appDir, "dist");
  const targetDist = path.join(stageDir, "dist");
  await cp(srcDist, targetDist, { recursive: true, force: true });

  // Copy bundled GDAL runtime if available locally so Windows users can run out of the box.
  const localGdalDir = path.join(rootDir, "apps", "desktop", "resources", "gdal");
  let includesBundledGdal = false;
  if (existsSync(localGdalDir)) {
    console.log("[package:gis-agent] Including bundled GDAL runtime...");
    await cp(localGdalDir, path.join(stageDir, "resources", "gdal"), { recursive: true, force: true });
    includesBundledGdal = true;
  }

  // Write Windows & Unix start scripts.
  const startBat = [
    "@echo off",
    "chcp 65001 >nul",
    "setlocal",
    "cd /d \"%~dp0\"",
    "if exist \"%~dp0resources\\gdal\\bin\" (",
    "  set \"DBSTUDIO_GDAL_BIN=%~dp0resources\\gdal\\bin\"",
    "  set \"GDAL_DATA=%~dp0resources\\gdal\\share\\gdal\"",
    "  set \"PROJ_DATA=%~dp0resources\\gdal\\share\\proj\"",
    ")",
    "if \"%GIS_AGENT_PORT%\"==\"\" set \"GIS_AGENT_PORT=4173\"",
    "echo [GIS AI Agent] Starting standalone server on http://127.0.0.1:%GIS_AGENT_PORT%",
    "node dist\\server\\server.js",
    "pause",
  ].join("\r\n") + "\r\n";

  const startSh = [
    "#!/usr/bin/env bash",
    "set -euo pipefail",
    "cd \"$(dirname \"$0\")\"",
    "export GIS_AGENT_PORT=\"${GIS_AGENT_PORT:-4173}\"",
    "echo \"[GIS AI Agent] Starting standalone server on http://127.0.0.1:${GIS_AGENT_PORT}\"",
    "exec node dist/server/server.js",
  ].join("\n") + "\n";

  await writeFile(path.join(stageDir, "start-gis-agent.bat"), startBat, "utf8");
  await writeFile(path.join(stageDir, "start-gis-agent.sh"), startSh, "utf8");

  const zipName = `db-studio-gis-agent-standalone-${version}-${isWin ? "win64" : process.platform}.zip`;
  const zipPath = path.join(releaseDir, zipName);
  await rm(zipPath, { force: true });

  console.log(`[package:gis-agent] Compressing archive ${zipName}...`);
  if (isWin) {
    run("powershell", [
      "-NoProfile",
      "-Command",
      `Compress-Archive -Path '${stageDir}' -DestinationPath '${zipPath}' -Force`,
    ]);
  } else {
    run("zip", ["-rq", zipPath, path.basename(stageDir)], releaseDir);
  }

  const manifest = {
    name: "@db-studio/gis-agent-standalone",
    version,
    builtAt: new Date().toISOString(),
    includesBundledGdal,
    artifacts: [
      {
        filename: zipName,
        sha256: sha256File(zipPath),
      },
    ],
  };
  await writeFile(path.join(releaseDir, "manifest.json"), JSON.stringify(manifest, null, 2), "utf8");
  console.log(`\n[package:gis-agent] Done! Output: ${zipPath}`);
}

main().catch((error) => {
  console.error("[package:gis-agent] Failed:", error);
  process.exit(1);
});

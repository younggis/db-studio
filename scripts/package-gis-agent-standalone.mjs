import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { cp, mkdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const appDir = path.join(rootDir, "apps", "gis-agent-standalone");
const releaseDir = process.env.GIS_AGENT_RELEASE_DIR
  ? path.resolve(process.env.GIS_AGENT_RELEASE_DIR)
  : path.join(rootDir, "release-gis-agent");
const pkg = JSON.parse(readFileSync(path.join(appDir, "package.json"), "utf8"));
const version = pkg.version || "0.1.0";
const isWin = process.platform === "win32";
const pnpmCmd = isWin ? "pnpm.cmd" : "pnpm";

function run(cmd, args, cwd = rootDir) {
  console.log(`\n> ${cmd} ${args.join(" ")}`);
  const useShell = isWin && /\.(cmd|bat)$/i.test(cmd);
  const res = spawnSync(cmd, args, {
    cwd,
    stdio: "inherit",
    shell: useShell,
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

  console.log(`[package:gis-agent] Deploying portable production bundle (hoisted, no junctions) into ${stageDir}...`);
  run(pnpmCmd, [
    "--filter",
    "@db-studio/gis-agent-standalone",
    "deploy",
    "--prod",
    "--legacy",
    "--config.node-linker=hoisted",
    "--config.shamefully-hoist=true",
    stageDir,
  ]);

  // Ensure built server & web dist artifacts are present in the deployed directory.
  const srcDist = path.join(appDir, "dist");
  const targetDist = path.join(stageDir, "dist");
  await cp(srcDist, targetDist, { recursive: true, force: true });

  // Remove stale nested release-gis-agent folder if pnpm deploy copied it from appDir.
  await rm(path.join(stageDir, "release-gis-agent"), { recursive: true, force: true });

  // Copy bundled GDAL runtime if available locally so Windows users can run out of the box.
  const localGdalDir = path.join(rootDir, "apps", "desktop", "resources", "gdal");
  let includesBundledGdal = false;
  if (existsSync(localGdalDir)) {
    console.log("[package:gis-agent] Including bundled GDAL runtime...");
    await cp(localGdalDir, path.join(stageDir, "resources", "gdal"), { recursive: true, force: true });
    includesBundledGdal = true;
  }

  // Ensure & copy bundled WhiteboxTools (MIT) runtime so standalone has 484+ tools out of the box.
  let includesBundledWhitebox = false;
  const ensureWhiteboxScript = path.join(rootDir, "scripts", "ensure-whitebox.mjs");
  if (existsSync(ensureWhiteboxScript)) {
    run(process.execPath, [ensureWhiteboxScript]);
  }
  const localWhiteboxDir = path.join(rootDir, "apps", "desktop", "resources", "whitebox");
  if (existsSync(localWhiteboxDir)) {
    console.log("[package:gis-agent] Including bundled WhiteboxTools runtime...");
    await cp(localWhiteboxDir, path.join(stageDir, "resources", "whitebox"), { recursive: true, force: true });
    includesBundledWhitebox = true;
  }

  // Write Windows & Unix start scripts.
  const startBat = [
    "@echo off",
    "chcp 65001 >nul",
    "setlocal",
    "cd /d \"%~dp0\"",
    "where node >nul 2>nul",
    "if errorlevel 1 (",
    "  echo [错误] 未检测到 Node.js，请先安装 Node.js 18+ 后重试。",
    "  pause",
    "  exit /b 1",
    ")",
    "if exist \"%~dp0resources\\gdal\\bin\" (",
    "  set \"DBSTUDIO_GDAL_BIN=%~dp0resources\\gdal\\bin\"",
    "  set \"PATH=%~dp0resources\\gdal\\bin;%PATH%\"",
    "  if exist \"%~dp0resources\\gdal\\data\" (",
    "    set \"GDAL_DATA=%~dp0resources\\gdal\\data\"",
    "  ) else if exist \"%~dp0resources\\gdal\\share\\gdal\" (",
    "    set \"GDAL_DATA=%~dp0resources\\gdal\\share\\gdal\"",
    "  )",
    "  if exist \"%~dp0resources\\gdal\\proj\" (",
    "    set \"PROJ_DATA=%~dp0resources\\gdal\\proj\"",
    "    set \"PROJ_LIB=%~dp0resources\\gdal\\proj\"",
    "  ) else if exist \"%~dp0resources\\gdal\\share\\proj\" (",
    "    set \"PROJ_DATA=%~dp0resources\\gdal\\share\\proj\"",
    "    set \"PROJ_LIB=%~dp0resources\\gdal\\share\\proj\"",
    "  )",
    ")",
    "if exist \"%~dp0resources\\whitebox\\whitebox_tools.exe\" (",
    "  set \"DBSTUDIO_WHITEBOX_BIN=%~dp0resources\\whitebox\\whitebox_tools.exe\"",
    ")",
    "if \"%GIS_AGENT_PORT%\"==\"\" set \"GIS_AGENT_PORT=4173\"",
    "set \"GIS_AGENT_URL=http://127.0.0.1:%GIS_AGENT_PORT%\"",
    "echo [Spatial Harness] Starting standalone server on %GIS_AGENT_URL%",
    "start \"\" cmd /c \"timeout /t 2 /nobreak >nul & start \"\" %GIS_AGENT_URL%\"",
    "node dist\\server\\server.js",
    "echo.",
    "echo [Spatial Harness] 服务已退出，错误码：%errorlevel%",
    "pause",
  ].join("\r\n") + "\r\n";

  const startSh = [
    "#!/usr/bin/env bash",
    "set -euo pipefail",
    "cd \"$(dirname \"$0\")\"",
    "if [[ -d \"./resources/gdal/bin\" ]]; then",
    "  export DBSTUDIO_GDAL_BIN=\"$PWD/resources/gdal/bin\"",
    "  export GDAL_DATA=\"$PWD/resources/gdal/data\"",
    "  export PROJ_DATA=\"$PWD/resources/gdal/proj\"",
    "  export PROJ_LIB=\"$PWD/resources/gdal/proj\"",
    "fi",
    "if [[ -f \"./resources/whitebox/whitebox_tools\" ]]; then",
    "  export DBSTUDIO_WHITEBOX_BIN=\"$PWD/resources/whitebox/whitebox_tools\"",
    "fi",
    "export GIS_AGENT_PORT=\"${GIS_AGENT_PORT:-4173}\"",
    "echo \"[Spatial Harness] Starting standalone server on http://127.0.0.1:${GIS_AGENT_PORT}\"",
    "exec node dist/server/server.js",
  ].join("\n") + "\n";

  await writeFile(path.join(stageDir, "start-gis-agent.bat"), startBat, "utf8");
  await writeFile(path.join(stageDir, "start-gis-agent.sh"), startSh, "utf8");

  // Smoke-check critical transitive workspace package resolution inside the staged bundle.
  const smokeRes = spawnSync(
    process.execPath,
    [
      "--input-type=module",
      "-e",
      "await import('@db-studio/shared'); await import('@db-studio/ai'); await import('@db-studio/gis-agent'); console.log('[package:gis-agent] Module resolution check OK');",
    ],
    { cwd: stageDir, stdio: "inherit" },
  );
  if (smokeRes.status !== 0) {
    throw new Error("Standalone bundle module resolution check failed (missing workspace dependency).");
  }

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
    includesBundledWhitebox,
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

// Unified release & packaging orchestrator for DB Studio (Web + Rust + Spatial Harness).
//
// All deliverables are collected under a single `release/` directory:
//   release/web-modern/        Web/Tauri modern installer (Win10/11 / Server 2016+)
//   release/web-legacy/        Web/Tauri Server 2012 R2 installer (WebView2 109 + Node 18)
//   release/web-test/          Web/Tauri quick local test exe
//   release/rust-native/       Rust native GPU edition portable directory + ZIP
//   release/rust-native-test/  Rust native quick debug test exe
//   release/spatial-harness/   Spatial Harness standalone Web/CLI portable package + ZIP
//
// Usage:
//   node scripts/release.mjs <target>
//   Targets: web-test | web-modern | web-legacy | rust-test | rust-release | harness-standalone | harness-docker | all | list
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { withRustToolchain } from "./lib/process-env.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const releaseRoot = path.join(root, "release");

const TARGETS = {
  "web-test": {
    label: "Web/Tauri 本地测试版",
    outDir: path.join(releaseRoot, "web-test"),
    run: buildWebTest,
  },
  "web-modern": {
    label: "Web/Tauri 现代版正式包 (Win10/11 / Server 2016+)",
    outDir: path.join(releaseRoot, "web-modern"),
    run: () => buildWebChannel("modern", path.join(releaseRoot, "web-modern")),
  },
  "web-legacy": {
    label: "Web/Tauri Server 2012 R2 兼容正式包 (WebView2 109 + Node 18)",
    outDir: path.join(releaseRoot, "web-legacy"),
    run: () => buildWebChannel("legacy", path.join(releaseRoot, "web-legacy")),
  },
  "rust-test": {
    label: "Rust 原生版快速测试编译 (Debug)",
    outDir: path.join(releaseRoot, "rust-native-test"),
    run: buildRustTest,
  },
  "rust-release": {
    label: "Rust 原生版正式交付包 (Release 免安装 + ZIP)",
    outDir: path.join(releaseRoot, "rust-native"),
    run: buildRustRelease,
  },
  "harness-standalone": {
    label: "Spatial Harness 独立便携包 (Web + CLI + ZIP)",
    outDir: path.join(releaseRoot, "spatial-harness"),
    run: buildHarnessStandalone,
  },
  "harness-docker": {
    label: "Spatial Harness Docker 镜像",
    outDir: null,
    run: buildHarnessDocker,
  },
};

function runCmd(cmd, args, opts = {}) {
  const env = withRustToolchain({ ...process.env, ...(opts.env ?? {}) });
  const isWinBatch = process.platform === "win32" && /\.(cmd|bat)$/i.test(cmd);
  const res = spawnSync(cmd, args, {
    cwd: opts.cwd ?? root,
    stdio: "inherit",
    env,
    shell: isWinBatch,
  });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(`命令执行失败 (${res.status}): ${cmd} ${args.join(" ")}`);
  }
}

function runPnpm(args) {
  const pnpmCmd = process.platform === "win32" ? "pnpm.cmd" : "pnpm";
  runCmd(pnpmCmd, args);
}

function resetDir(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
}

function copyDirContents(src, dst) {
  if (!fs.existsSync(src)) return;
  fs.mkdirSync(dst, { recursive: true });
  for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
    const from = path.join(src, entry.name);
    const to = path.join(dst, entry.name);
    if (entry.isDirectory()) {
      fs.cpSync(from, to, { recursive: true, force: true });
    } else {
      fs.copyFileSync(from, to);
    }
  }
}

function sha256File(file) {
  return createHash("sha256").update(fs.readFileSync(file)).digest("hex").toUpperCase();
}

function ensureMediumIntegrity(dir) {
  if (process.platform !== "win32" || !dir || !fs.existsSync(dir)) return;
  try {
    spawnSync("icacls", [dir, "/setintegritylevel", "(OI)(CI)Medium", "/T", "/C", "/Q"], {
      stdio: "ignore",
    });
  } catch {
    // Best-effort: ignored if running inside a restricted sandbox.
  }
}

function summarizeDir(dir) {
  if (!dir || !fs.existsSync(dir)) return;
  ensureMediumIntegrity(releaseRoot);
  ensureMediumIntegrity(dir);
  console.log(`\n[交付产物] ${dir}`);
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      console.log(`  [目录] ${entry.name}\\`);
    } else {
      const mb = (fs.statSync(full).size / 1024 / 1024).toFixed(2);
      const hash = /\.(exe|zip|msi)$/i.test(entry.name) ? `  SHA256=${sha256File(full).slice(0, 16)}...` : "";
      console.log(`  [文件] ${entry.name} (${mb} MB)${hash}`);
    }
  }
}

function readAppVersion() {
  const pkg = JSON.parse(fs.readFileSync(path.join(root, "apps", "desktop", "package.json"), "utf8"));
  return pkg.version || "0.1.0";
}

function buildWebTest() {
  runPnpm(["run", "package:test"]);
  const outDir = TARGETS["web-test"].outDir;
  resetDir(outDir);
  const exe = path.join(root, "src-tauri", "target", "release", "db-studio-desktop.exe");
  if (fs.existsSync(exe)) {
    fs.copyFileSync(exe, path.join(outDir, "db-studio-desktop.exe"));
  }
  const gdalSrc = path.join(root, "src-tauri", "target", "release", "gdal");
  if (fs.existsSync(gdalSrc)) {
    fs.cpSync(gdalSrc, path.join(outDir, "gdal"), { recursive: true, force: true });
  }
  summarizeDir(outDir);
}

function buildWebChannel(channel, outDir) {
  runPnpm(["run", `package:${channel}`]);
  const srcDir = path.join(root, "release-tauri", channel);
  resetDir(outDir);
  copyDirContents(srcDir, outDir);
  summarizeDir(outDir);
}

function ensureWhiteboxStaged() {
  runCmd(process.execPath, [path.join(root, "scripts", "ensure-whitebox.mjs")]);
}

function buildRustTest() {
  ensureWhiteboxStaged();
  runCmd("cargo", ["build", "--manifest-path", path.join(root, "crates", "Cargo.toml"), "-p", "app-native"]);
  const outDir = TARGETS["rust-test"].outDir;
  resetDir(outDir);
  const exe = path.join(root, "crates", "target", "debug", "db-studio-next.exe");
  if (fs.existsSync(exe)) {
    fs.copyFileSync(exe, path.join(outDir, "db-studio-next.exe"));
  }
  const gdalCandidates = [
    path.join(root, "apps", "desktop", "resources", "gdal"),
    path.join(root, "src-tauri", "gdal"),
  ];
  const gdalSrc = gdalCandidates.find((p) => fs.existsSync(p));
  if (gdalSrc) {
    fs.cpSync(gdalSrc, path.join(outDir, "gdal"), { recursive: true, force: true });
  }
  const wbSrc = [
    path.join(root, "apps", "desktop", "resources", "whitebox"),
    path.join(root, "src-tauri", "whitebox"),
  ].find((p) => fs.existsSync(p));
  if (wbSrc) {
    fs.cpSync(wbSrc, path.join(outDir, "whitebox"), { recursive: true, force: true });
  }
  summarizeDir(outDir);
}

function buildRustRelease() {
  ensureWhiteboxStaged();
  const version = readAppVersion();
  runCmd("cargo", ["build", "--release", "--manifest-path", path.join(root, "crates", "Cargo.toml"), "-p", "app-native"]);
  const srcExe = path.join(root, "crates", "target", "release", "db-studio-next.exe");
  if (!fs.existsSync(srcExe)) {
    throw new Error(`未找到编译产物：${srcExe}`);
  }
  const outDir = TARGETS["rust-release"].outDir;
  const folderName = `db-studio-next-${version}-win64`;
  const bundleDir = path.join(outDir, folderName);
  const zipPath = path.join(outDir, `${folderName}.zip`);
  resetDir(outDir);
  fs.mkdirSync(bundleDir, { recursive: true });
  fs.copyFileSync(srcExe, path.join(bundleDir, "db-studio-next.exe"));
  // Stage bundled GDAL runtime next to db-studio-next.exe when present
  const gdalCandidates = [
    path.join(root, "apps", "desktop", "resources", "gdal"),
    path.join(root, "src-tauri", "gdal"),
    path.join(root, "src-tauri", "target", "release", "gdal"),
  ];
  const gdalSrc = gdalCandidates.find((p) => fs.existsSync(p));
  if (gdalSrc) {
    fs.cpSync(gdalSrc, path.join(bundleDir, "gdal"), { recursive: true, force: true });
  } else {
    console.warn("[warn] 未找到内置 GDAL 运行时目录，Spatial Harness 将依赖系统 PATH 中的 GDAL。");
  }
  const wbSrc = [
    path.join(root, "apps", "desktop", "resources", "whitebox"),
    path.join(root, "src-tauri", "whitebox"),
  ].find((p) => fs.existsSync(p));
  if (wbSrc) {
    fs.cpSync(wbSrc, path.join(bundleDir, "whitebox"), { recursive: true, force: true });
  }
  fs.writeFileSync(
    path.join(bundleDir, "README.txt"),
    `DB Studio Next (Rust 原生 GPU 版) v${version}\n直接双击 db-studio-next.exe 启动，无需安装 WebView2 或 Node.js。\n`,
    "utf8",
  );
  if (process.platform === "win32") {
    runCmd("powershell.exe", [
      "-NoProfile",
      "-ExecutionPolicy",
      "Bypass",
      "-Command",
      `Compress-Archive -Path '${bundleDir}' -DestinationPath '${zipPath}' -Force`,
    ]);
  }
  summarizeDir(outDir);
}

function buildHarnessStandalone() {
  const outDir = TARGETS["harness-standalone"].outDir;
  resetDir(outDir);
  const pnpmCmd = process.platform === "win32" ? "pnpm.cmd" : "pnpm";
  runCmd(pnpmCmd, ["run", "package:gis-agent"], {
    env: { GIS_AGENT_RELEASE_DIR: outDir },
  });
  summarizeDir(outDir);
}

function buildHarnessDocker() {
  runPnpm(["run", "package:gis-agent:docker"]);
  console.log("\n[完成] Docker 镜像构建成功：db-studio/gis-agent-standalone:latest");
  console.log("       启动命令：docker compose -f apps/gis-agent-standalone/docker-compose.yml up -d");
}

function printHelp() {
  console.log("DB Studio 统一打包命令：node scripts/release.mjs <target>\n");
  for (const [key, info] of Object.entries(TARGETS)) {
    const dest = info.outDir ? path.relative(root, info.outDir) : "(Docker 镜像)";
    console.log(`  ${key.padEnd(20)} ${info.label}  ->  ${dest}`);
  }
  console.log(`  ${"all".padEnd(20)} 一键打包全部正式版 (web-modern + web-legacy + rust-release + harness-standalone)`);
}

const target = (process.argv[2] ?? "").trim().toLowerCase();
if (!target || target === "list" || target === "--help" || target === "-h") {
  printHelp();
  process.exit(0);
}

if (target === "all") {
  for (const name of ["web-modern", "web-legacy", "rust-release", "harness-standalone"]) {
    console.log(`\n==================== [${name}] ${TARGETS[name].label} ====================`);
    TARGETS[name].run();
  }
  console.log(`\n[全部完成] 所有正式包已统一输出至 ${releaseRoot}`);
  process.exit(0);
}

const entry = TARGETS[target];
if (!entry) {
  console.error(`未知打包目标：${target}\n`);
  printHelp();
  process.exit(1);
}

console.log(`\n==================== [${target}] ${entry.label} ====================`);
entry.run();
console.log("\n[完成] 打包成功！");

#!/usr/bin/env node
/**
 * Automatically ensures the MIT-licensed WhiteboxTools binary is staged under
 * `apps/desktop/resources/whitebox/whitebox_tools.exe` so both Rust native and
 * Web/Tauri builds bundle it out of the box with zero manual downloads.
 */
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(__dirname, "..");
const targetDir = path.join(root, "apps", "desktop", "resources", "whitebox");
const exeName = process.platform === "win32" ? "whitebox_tools.exe" : "whitebox_tools";
const targetExe = path.join(targetDir, exeName);

const DOWNLOAD_URLS = process.platform === "win32"
  ? [
      process.env.DBSTUDIO_WHITEBOX_URL,
      "https://www.whiteboxgeo.com/WBT_Windows/WhiteboxTools_win_amd64.zip",
    ].filter(Boolean)
  : process.platform === "darwin"
    ? [
        process.env.DBSTUDIO_WHITEBOX_URL,
        "https://www.whiteboxgeo.com/WBT_Darwin/WhiteboxTools_darwin_amd64.zip",
      ].filter(Boolean)
    : [
        process.env.DBSTUDIO_WHITEBOX_URL,
        "https://www.whiteboxgeo.com/WBT_Linux/WhiteboxTools_linux_amd64.zip",
      ].filter(Boolean);

function isReady() {
  if (!fs.existsSync(targetExe)) return false;
  const stat = fs.statSync(targetExe);
  return stat.isFile() && stat.size > 1024 * 1024;
}

function findFileRecursive(dir, predicate) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      const found = findFileRecursive(full, predicate);
      if (found) return found;
    } else if (predicate(entry.name, full)) {
      return full;
    }
  }
  return null;
}

async function downloadToFile(url, dest) {
  console.log(`[whitebox] 正在自动下载 WhiteboxTools (MIT): ${url}`);
  const res = await fetch(url, { redirect: "follow" });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} ${res.statusText}`);
  }
  const buf = Buffer.from(await res.arrayBuffer());
  fs.writeFileSync(dest, buf);
  console.log(`[whitebox] 下载完成 (${(buf.length / 1024 / 1024).toFixed(2)} MB)`);
}

function extractZip(zipPath, extractDir) {
  fs.mkdirSync(extractDir, { recursive: true });
  if (process.platform === "win32") {
    const r = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        `Expand-Archive -Path '${zipPath}' -DestinationPath '${extractDir}' -Force`,
      ],
      { stdio: "inherit" },
    );
    if (r.status !== 0) throw new Error(`Expand-Archive 失败 (${r.status})`);
  } else {
    const r = spawnSync("unzip", ["-oq", zipPath, "-d", extractDir], { stdio: "inherit" });
    if (r.status !== 0) throw new Error(`unzip 失败 (${r.status})`);
  }
}

export async function ensureWhitebox({ force = false } = {}) {
  if (!force && isReady()) {
    console.log(`[whitebox] 已内置就绪：${targetExe}`);
    return targetExe;
  }

  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "db-studio-wbt-"));
  const zipPath = path.join(tmpRoot, "whitebox.zip");
  const extractDir = path.join(tmpRoot, "extracted");

  try {
    let lastErr;
    for (const url of DOWNLOAD_URLS) {
      try {
        await downloadToFile(url, zipPath);
        lastErr = null;
        break;
      } catch (err) {
        lastErr = err;
        console.warn(`[whitebox] 从 ${url} 下载失败：${err instanceof Error ? err.message : String(err)}`);
      }
    }
    if (lastErr) throw lastErr;

    extractZip(zipPath, extractDir);
    const foundExe = findFileRecursive(extractDir, (name) => name.toLowerCase() === exeName.toLowerCase());
    if (!foundExe) {
      throw new Error(`解压包内未找到 ${exeName}`);
    }

    fs.mkdirSync(targetDir, { recursive: true });
    fs.copyFileSync(foundExe, targetExe);
    if (process.platform !== "win32") {
      fs.chmodSync(targetExe, 0o755);
    }

    const wbtParent = path.dirname(foundExe);
    const pluginsDir = path.join(wbtParent, "plugins");
    if (fs.existsSync(pluginsDir)) {
      fs.cpSync(pluginsDir, path.join(targetDir, "plugins"), { recursive: true, force: true });
    }
    const licenseFile = findFileRecursive(extractDir, (name) => /^license(\.txt|\.md)?$/i.test(name));
    if (licenseFile) {
      fs.copyFileSync(licenseFile, path.join(targetDir, "LICENSE.txt"));
    }

    const ver = spawnSync(targetExe, ["--version"], { encoding: "utf8", windowsHide: true });
    if (ver.status !== 0) {
      throw new Error(`whitebox_tools 自检失败 (${ver.status}): ${ver.stderr || ver.stdout}`);
    }
    const verLine = (ver.stdout || "").trim().split(/\r?\n/)[0] ?? "OK";
    console.log(`[whitebox] 内置成功：${targetExe} (${verLine})`);
    return targetExe;
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
}

const isDirectRun = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirectRun) {
  const force = process.argv.includes("--force");
  ensureWhitebox({ force }).catch((err) => {
    console.error(`[whitebox] 自动内置失败：${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  });
}

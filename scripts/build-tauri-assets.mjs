// Builds the renderer and sidecar that `tauri build` embeds.
//
// `--legacy` selects the Windows Server 2012 R2 payload: the sidecar targets
// Node 18, replaces `node:sqlite` with the better-sqlite3 shim and carries the
// Node 18 runtime. Both variants write to the same `dist/bundle`.
//
// Runs the sidecar bundle and Vite renderer build in parallel and preserves the
// staged `monaco/` directory across builds so unchanged Monaco assets are not
// copied hundreds of times on every package.
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const legacy = process.argv.includes("--legacy");
const pnpm = process.env.npm_execpath;

if (!pnpm) throw new Error("Run this script through pnpm so npm_execpath is set.");

function runAsync(command, args, cwd = root) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd, stdio: "inherit", env: process.env });
    child.on("error", reject);
    child.on("close", (code) => {
      if (code === 0) resolve();
      else reject(new Error(`${command} ${args.join(" ")} exited with code ${code}`));
    });
  });
}

// Clean previous renderer outputs while preserving `monaco/` for fast incremental staging.
const frontendDist = path.join(root, "src-tauri", "frontend-dist");
if (fs.existsSync(frontendDist)) {
  for (const entry of fs.readdirSync(frontendDist)) {
    if (entry === "monaco") continue;
    fs.rmSync(path.join(frontendDist, entry), { recursive: true, force: true });
  }
}

const sidecarArgs = ["--filter", "@db-studio/tauri-sidecar", "exec", "node", "build.mjs"];
if (legacy) sidecarArgs.push("--legacy");

console.log(`tauri assets: building sidecar (${legacy ? "legacy" : "modern"}) and renderer in parallel`);
await Promise.all([
  runAsync(process.execPath, [pnpm, ...sidecarArgs]),
  runAsync(process.execPath, [
    pnpm,
    "--filter",
    "@db-studio/desktop",
    "exec",
    "vite",
    "build",
    "--mode",
    "tauri",
    "--outDir",
    "../../src-tauri/frontend-dist",
    "--emptyOutDir=false",
  ]),
]);

console.log("tauri assets: monaco and renderer support files");
await runAsync(process.execPath, [path.join(root, "scripts", "stage-renderer-assets.mjs")]);

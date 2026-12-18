// Builds the Rust native GIS addon (`crates/gis-node`), stages it into
// `packages/gis/native/`, runs the Windows Server 2012 R2 PE import-table
// compatibility gate, and smoke-tests loading under both Modern Node and
// Legacy Node 18.20.8 (if staged in `src-tauri/node-runtime/node.exe`).
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { withRustToolchain } from "./lib/process-env.mjs";
import { checkWin2012Compat } from "./check-win2012-compat.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const cratesDir = path.join(root, "crates");
const manifestPath = path.join(cratesDir, "Cargo.toml");
const offline = process.argv.includes("--offline");
const profile = process.argv.includes("--debug") ? "debug" : "release";

const cargoArgs = ["build", "--manifest-path", manifestPath, "-p", "gis-node"];
if (profile === "release") cargoArgs.push("--release");
if (offline) cargoArgs.push("--offline");

console.log(`[gis-native] Building crates/gis-node (${profile})...`);
execFileSync("cargo", cargoArgs, {
  cwd: root,
  stdio: "inherit",
  env: withRustToolchain(),
});

const builtLibName = process.platform === "win32"
  ? "gis_node.dll"
  : process.platform === "darwin"
    ? "libgis_node.dylib"
    : "libgis_node.so";
const builtPath = path.join(cratesDir, "target", profile, builtLibName);
if (!fs.existsSync(builtPath)) {
  throw new Error(`Expected built native library at ${builtPath}`);
}

const addonName = `gis-native.${process.platform}-${process.arch}.node`;
const nativeDir = path.join(root, "packages", "gis", "native");
fs.mkdirSync(nativeDir, { recursive: true });
const stagedPath = path.join(nativeDir, addonName);
fs.copyFileSync(builtPath, stagedPath);
console.log(`[gis-native] Staged ${stagedPath} (${(fs.statSync(stagedPath).size / 1024).toFixed(1)} KiB)`);

if (process.platform === "win32") {
  const compat = checkWin2012Compat(stagedPath);
  if (!compat.compatible) {
    console.error(`[gis-native] Windows Server 2012 R2 compatibility check FAILED:`);
    for (const v of compat.violations) console.error(`  - ${v}`);
    process.exit(1);
  }
  console.log(
    `[gis-native] Win2012R2 PE gate OK (subsystem ${compat.subsystemVersion}, DLLs: ${[...compat.imports.keys()].join(", ")})`,
  );
}

function smokeTestNode(nodeExe, label) {
  const script = [
    `const addon = require(${JSON.stringify(stagedPath)});`,
    `const info = JSON.parse(addon.engineInfoJson());`,
    `if (info.name !== 'dbstudio-gis-core') throw new Error('unexpected engine info: ' + JSON.stringify(info));`,
    `console.log('[gis-native] Smoke test OK on ${label} (' + process.version + '): ' + info.name + '@' + info.version + ' threads=' + info.rayonThreads);`,
  ].join("\n");
  execFileSync(nodeExe, ["-e", script], { cwd: root, stdio: "inherit" });
}

smokeTestNode(process.execPath, "modern");

const legacyNode = path.join(root, "src-tauri", "node-runtime", "node.exe");
if (process.platform === "win32" && fs.existsSync(legacyNode)) {
  smokeTestNode(legacyNode, "legacy-win2012r2");
}

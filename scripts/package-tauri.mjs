// Packages one Tauri channel: installers plus a portable archive.
//
// `tauri build` produces the NSIS/MSI installers and stages the runtime files
// under `src-tauri/target/release`. This script collects exactly those files
// into a portable directory, zips it, and copies everything into
// `release-tauri/<channel>/` with stable names and a manifest.
//
// Usage:
//   pnpm run package:modern
//   pnpm run package:legacy
//   node scripts/package-tauri.mjs --channel modern --portable-only
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { withRustToolchain } from "./lib/process-env.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const pnpm = process.env.npm_execpath;
if (!pnpm) throw new Error("Run this script through pnpm so npm_execpath is set.");

const args = process.argv.slice(2);
const option = (name, fallback) => {
  const index = args.indexOf(name);
  return index >= 0 ? args[index + 1] : fallback;
};
const channel = option("--channel", "modern");
if (!["modern", "legacy"].includes(channel)) throw new Error(`Unknown channel: ${channel}`);
const portableOnly = args.includes("--portable-only");

const configs = {
  modern: "src-tauri/tauri.modern.conf.json",
  legacy: "src-tauri/tauri.legacy.conf.json",
};
const release = path.join(root, "src-tauri", "target", "release");
const output = path.join(root, "release-tauri", channel);
const tauriConfig = path.join(root, "src-tauri", "tauri.conf.json");
const version = JSON.parse(fs.readFileSync(tauriConfig, "utf8")).version;

function run(command, commandArgs, cwd = root) {
  execFileSync(command, commandArgs, { cwd, stdio: "inherit", env: withRustToolchain() });
}

function requireFile(file, hint) {
  if (!fs.existsSync(file)) throw new Error(`${file} is missing.\n${hint}`);
}

if (channel === "legacy") {
  requireFile(
    path.join(root, "src-tauri", "webview2-runtime", "msedgewebview2.exe"),
    "Fetch the fixed WebView2 runtime first: pnpm --filter @db-studio/desktop run tauri:webview2",
  );
  requireFile(
    path.join(root, "src-tauri", "node-runtime", "node.exe"),
    "Fetch the Node 18 runtime first: pnpm --filter @db-studio/desktop run tauri:node",
  );
}

if (!portableOnly) {
  console.log(`package: building the ${channel} channel`);
  run(process.execPath, [pnpm, "exec", "tauri", "build", "--config", configs[channel]]);
}

// The layout `tauri build` leaves behind, plus the portable copy.
const files = ["db-studio-desktop.exe"];
const directories = ["gdal", "sidecar"];
if (channel === "legacy") directories.push("webview2-runtime");
for (const name of files) {
  requireFile(path.join(release, name), `Run the ${channel} build first.`);
}

fs.rmSync(output, { recursive: true, force: true });
fs.mkdirSync(output, { recursive: true });

const portable = path.join(output, "portable");
fs.mkdirSync(portable, { recursive: true });
for (const name of files) {
  fs.copyFileSync(path.join(release, name), path.join(portable, name));
}
for (const name of directories) {
  const source = path.join(release, name);
  if (!fs.existsSync(source)) continue;
  fs.cpSync(source, path.join(portable, name), { recursive: true, dereference: true });
}

const product = channel === "legacy" ? "DB Studio (Server 2012 R2)" : "DB Studio";
fs.writeFileSync(
  path.join(portable, "PORTABLE.txt"),
  [
    `${product} ${version} — 免安装版`,
    "",
    "Run db-studio-desktop.exe from this directory.",
    channel === "legacy"
      ? "WebView2 109 and Node 18 are included; nothing has to be installed."
      : "A WebView2 runtime must already be installed (Windows 10/11 ship one).",
    "Keep the folder structure intact: the application resolves sidecar/, gdal/",
    "and webview2-runtime/ relative to the executable.",
    "",
  ].join("\r\n"),
);

const archive = path.join(output, `DB-Studio-${version}-${channel}-x64-portable.zip`);
if (fs.existsSync(archive)) fs.rmSync(archive);
// bsdtar writes a zip from a directory without needing extra tooling.
run("tar.exe", ["-a", "-c", "-f", archive, "-C", portable, "."], root);

// The bundle directory can hold artifacts from earlier runs (other channels
// share it), so only the newest file of each type is copied.
function newest(directory, extension) {
  const entries = fs.readdirSync(directory)
    .filter((name) => name.endsWith(extension))
    .map((name) => ({ name, time: fs.statSync(path.join(directory, name)).mtimeMs }))
    .sort((left, right) => right.time - left.time);
  return entries[0]?.name;
}

const artifacts = [];
const installers = [
  ["nsis", ".exe", `DB-Studio-${version}-${channel}-x64-setup.exe`],
  ["msi", ".msi", `DB-Studio-${version}-${channel}-x64.msi`],
];
// Refuse to package installers from the other channel: both channels write to
// the same bundle directory, so a stale build would be renamed silently.
const channelMarker = channel === "legacy" ? "Server 2012 R2" : "DB Studio_";
for (const [directory] of installers) {
  const source = path.join(root, "src-tauri", "target", "release", "bundle", directory);
  const name = newest(source, directory === "msi" ? ".msi" : ".exe");
  if (name && !name.includes(channelMarker)) {
    throw new Error(
      `The ${channel} bundle directory holds "${name}", which belongs to the other channel. ` +
      `Run the ${channel} build first (pnpm run package:${channel}).`,
    );
  }
}

for (const [directory, extension, fileName] of installers) {
  const source = path.join(root, "src-tauri", "target", "release", "bundle", directory);
  const name = newest(source, extension);
  if (!name) continue;
  const target = path.join(output, fileName);
  fs.copyFileSync(path.join(source, name), target);
  artifacts.push(target);
}

const sha256 = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const entry = (file) => ({
  file: path.basename(file),
  bytes: fs.statSync(file).size,
  sha256: sha256(file),
});
const manifest = {
  product,
  channel,
  version,
  webview2: channel === "legacy" ? "109.0.1518.78 (bundled)" : "installed runtime",
  node: channel === "legacy" ? "18.20.8 (bundled)" : "system node",
  installers: artifacts.map(entry),
  portable: entry(archive),
};
fs.writeFileSync(path.join(output, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
fs.rmSync(portable, { recursive: true, force: true });

console.log(`package: ${channel} channel ready at ${output}`);
for (const item of [manifest.portable, ...manifest.installers]) {
  console.log(`  ${item.file}  ${(item.bytes / 1024 / 1024).toFixed(1)} MiB  ${item.sha256}`);
}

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
import { pruneWebview2Runtime } from "./prune-webview2-runtime.mjs";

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
const withPortable = args.includes("--with-portable") || args.includes("--portable-only");
const portableOnly = args.includes("--portable-only");
const noBump = args.includes("--no-bump") || portableOnly;

const configs = {
  modern: "src-tauri/tauri.modern.conf.json",
  legacy: "src-tauri/tauri.legacy.conf.json",
};
const release = path.join(root, "src-tauri", "target", "release");
const output = path.join(root, "release-tauri", channel);
const tauriConfigPath = path.join(root, "src-tauri", "tauri.conf.json");
const cargoTomlPath = path.join(root, "src-tauri", "Cargo.toml");
const desktopPkgPath = path.join(root, "apps", "desktop", "package.json");

function bumpPatchVersion(current) {
  const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(current.trim());
  if (!match) throw new Error(`Invalid semver version: ${current}`);
  return `${match[1]}.${match[2]}.${Number(match[3]) + 1}`;
}

function syncVersionFiles(nextVersion) {
  const tauriJson = JSON.parse(fs.readFileSync(tauriConfigPath, "utf8"));
  tauriJson.version = nextVersion;
  fs.writeFileSync(tauriConfigPath, `${JSON.stringify(tauriJson, null, 2)}\n`);

  const desktopPkg = JSON.parse(fs.readFileSync(desktopPkgPath, "utf8"));
  desktopPkg.version = nextVersion;
  fs.writeFileSync(desktopPkgPath, `${JSON.stringify(desktopPkg, null, 2)}\n`);

  const cargoToml = fs.readFileSync(cargoTomlPath, "utf8");
  const updatedCargo = cargoToml.replace(
    /^(\[package\][\s\S]*?^version\s*=\s*")[^"]+(")/m,
    `$1${nextVersion}$2`,
  );
  fs.writeFileSync(cargoTomlPath, updatedCargo);
}

let version = JSON.parse(fs.readFileSync(tauriConfigPath, "utf8")).version;
if (!noBump) {
  const previous = version;
  version = bumpPatchVersion(previous);
  syncVersionFiles(version);
  console.log(`package: bumped version ${previous} -> ${version}`);
}

function run(command, commandArgs, cwd = root, extraEnv = {}) {
  execFileSync(command, commandArgs, {
    cwd,
    stdio: "inherit",
    env: { ...withRustToolchain(), ...extraEnv },
  });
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
  pruneWebview2Runtime(path.join(root, "src-tauri", "webview2-runtime"));
}

const nsisBundleDir = path.join(root, "src-tauri", "target", "release", "bundle", "nsis");
if (!portableOnly) {
  run(process.execPath, [path.join(root, "scripts", "ensure-whitebox.mjs")], root);
  // Clear prior NSIS outputs so modern/legacy never pick up a stale installer from the other channel.
  fs.rmSync(nsisBundleDir, { recursive: true, force: true });
  // The Tauri build copies `apps/tauri-sidecar/dist/bundle` into this staging
  // directory without deleting files from the previous channel. Remove it so
  // the legacy `node.exe`/`better-sqlite3` bundle never leaks into modern (or
  // the modern bundle into legacy).
  fs.rmSync(path.join(release, "sidecar"), { recursive: true, force: true });
  console.log(`package: building the ${channel} channel`);
  // getrandom 0.3/0.4 defaults to ProcessPrng (Win10+) on modern rustc, which
  // fails to load on Windows Server 2012 R2. Force its RtlGenRandom backend
  // for the legacy channel, then gate the produced PE on Win2012R2 imports.
  const legacyFlags = '--cfg getrandom_backend="windows_legacy" -C link-arg=/FORCE:MULTIPLE';
  const rustFlags = channel === "legacy"
    ? [process.env.RUSTFLAGS, legacyFlags].filter(Boolean).join(" ")
    : process.env.RUSTFLAGS;
  run(process.execPath, [pnpm, "exec", "tauri", "build", "--config", configs[channel]], root,
    rustFlags ? { RUSTFLAGS: rustFlags } : {});
  if (channel === "legacy") {
    run(process.execPath, [path.join(root, "scripts", "check-win2012-compat.mjs"), path.join(release, "db-studio-desktop.exe")]);
  }
  const stagedSidecar = path.join(release, "sidecar");
  if (channel === "modern") {
    if (fs.existsSync(path.join(stagedSidecar, "node.exe"))
      || fs.existsSync(path.join(stagedSidecar, "node_modules", "better-sqlite3"))) {
      throw new Error("Modern sidecar staging contains legacy runtime files.");
    }
  } else if (!fs.existsSync(path.join(stagedSidecar, "node.exe"))
    || !fs.existsSync(path.join(stagedSidecar, "node_modules", "better-sqlite3"))) {
    throw new Error("Legacy sidecar staging is missing the bundled Node 18 runtime.");
  }
}

const files = ["db-studio-desktop.exe"];
const directories = ["gdal", "whitebox", "sidecar"];
if (channel === "legacy") directories.push("webview2-runtime");
for (const name of files) {
  requireFile(path.join(release, name), `Run the ${channel} build first.`);
}

fs.rmSync(output, { recursive: true, force: true });
fs.mkdirSync(output, { recursive: true });

const product = "DB Studio";
const sha256 = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const entry = (file) => ({
  file: path.basename(file),
  bytes: fs.statSync(file).size,
  sha256: sha256(file),
});

let portableEntry;
if (withPortable) {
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
  run("tar.exe", ["-a", "-c", "-f", archive, "-C", portable, "."], root);
  fs.rmSync(portable, { recursive: true, force: true });
  portableEntry = entry(archive);
}

function newest(directory, extension) {
  if (!fs.existsSync(directory)) return undefined;
  const entries = fs.readdirSync(directory)
    .filter((name) => name.endsWith(extension))
    .map((name) => ({ name, time: fs.statSync(path.join(directory, name)).mtimeMs }))
    .sort((left, right) => right.time - left.time);
  return entries[0]?.name;
}

const artifacts = [];
if (!portableOnly) {
  const installerName = newest(nsisBundleDir, ".exe");
  if (!installerName) {
    throw new Error(`No NSIS .exe installer found in ${nsisBundleDir}.`);
  }
  const target = path.join(output, `DB-Studio-${version}-${channel}-x64-setup.exe`);
  fs.copyFileSync(path.join(nsisBundleDir, installerName), target);
  artifacts.push(target);
}

const manifest = {
  product,
  channel,
  version,
  webview2: channel === "legacy" ? "109.0.1518.78 (bundled)" : "installed runtime",
  node: channel === "legacy" ? "18.20.8 (bundled)" : "system node",
  installers: artifacts.map(entry),
  ...(portableEntry ? { portable: portableEntry } : {}),
};
fs.writeFileSync(path.join(output, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);

console.log(`package: ${channel} channel ready at ${output}`);
for (const item of [...manifest.installers, ...(portableEntry ? [portableEntry] : [])]) {
  console.log(`  ${item.file}  ${(item.bytes / 1024 / 1024).toFixed(1)} MiB  ${item.sha256}`);
}

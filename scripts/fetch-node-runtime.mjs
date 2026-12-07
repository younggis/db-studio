// Stages the Node runtime the Windows Server 2012 R2 bundle needs.
//
// The Tauri shell runs the business logic in a Node sidecar. Node 20 and
// newer do not start on the Windows Server 2012 R2 kernel, and Node 18 is the
// last release line that does. A machine running that server has no reason to
// have Node installed, so the legacy bundle carries its own copy next to the
// sidecar. The Rust shell prefers `sidecar/node.exe` over the `node` on PATH.
//
// Usage:
//   node scripts/fetch-node-runtime.mjs            # v18.20.8 win-x64
//   node scripts/fetch-node-runtime.mjs --version 18.20.8
//
// The archive and the published checksum list are cached in `.cache/`, so a
// second build does not download anything.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { copyFile, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const cache = path.join(root, ".cache", "node-runtime");
const target = path.join(root, "src-tauri", "node-runtime", "node.exe");
const version = (() => {
  const index = process.argv.indexOf("--version");
  return index > 0 ? process.argv[index + 1] : "18.20.8";
})();
const zipName = `node-v${version}-win-x64.zip`;
const base = `https://nodejs.org/dist/v${version}`;

if (process.platform !== "win32") {
  throw new Error("The Node runtime is only staged for the Windows bundle.");
}

await mkdir(cache, { recursive: true });
await mkdir(path.dirname(target), { recursive: true });

const archive = path.join(cache, zipName);
const checksums = path.join(cache, "SHASUMS256.txt");

async function download(url, destination) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url} answered ${response.status}`);
  const body = Buffer.from(await response.arrayBuffer());
  await writeFile(destination, body);
  return body;
}

if (!existsSync(checksums)) {
  console.log(`Downloading ${base}/SHASUMS256.txt`);
  await download(`${base}/SHASUMS256.txt`, checksums);
}
const expected = (await readFile(checksums, "utf8"))
  .split(/\r?\n/)
  .map((line) => line.trim().split(/\s+/))
  .find((parts) => parts[1] === zipName)?.[0];
if (!expected) throw new Error(`${zipName} is not listed in SHASUMS256.txt`);

let archiveHash = "";
if (existsSync(archive)) {
  archiveHash = createHash("sha256").update(await readFile(archive)).digest("hex");
}
if (archiveHash !== expected) {
  console.log(`Downloading ${base}/${zipName}`);
  await download(`${base}/${zipName}`, archive);
  archiveHash = createHash("sha256").update(await readFile(archive)).digest("hex");
  if (archiveHash !== expected) {
    await rm(archive, { force: true });
    throw new Error(`Checksum mismatch for ${zipName}: ${archiveHash} != ${expected}`);
  }
}

const unpacked = path.join(cache, `node-v${version}-win-x64`);
await rm(unpacked, { recursive: true, force: true });
execFileSync("tar.exe", ["-xf", archive, "-C", cache], { stdio: "inherit" });
const source = path.join(unpacked, "node.exe");
if (!existsSync(source)) throw new Error(`The archive did not contain node.exe: ${source}`);
await copyFile(source, target);

const versionText = execFileSync(target, ["--version"], { encoding: "utf8" }).trim();
const major = Number(versionText.replace(/^v/, "").split(".")[0]);
if (major !== 18) throw new Error(`Expected the Node 18 runtime, got ${versionText}`);
await writeFile(path.join(path.dirname(target), ".version"), `${versionText}\n`);
console.log(`Staged ${versionText} at ${target}`);

// Compare two extracted Legacy NSIS payloads before packaging a sidecar-only update.
// node scripts/package-legacy-sidecar-update.mjs <base> <target> <output.zip>
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { copyFile, mkdir, mkdtemp, readdir, rmdir, unlink, writeFile } from "node:fs/promises";
import path from "node:path";

const [base, target, output] = process.argv.slice(2);
if (!base || !target || !output || path.extname(output).toLowerCase() !== ".zip") {
  throw new Error("Specify the base payload, target payload, and output .zip.");
}
const archive = path.resolve(output);
const shell = "db-studio-desktop.exe";
const updated = "sidecar/index.js";

async function hash(file) {
  const digest = createHash("sha256");
  for await (const chunk of createReadStream(file)) digest.update(chunk);
  return digest.digest("hex");
}

async function inventory(root) {
  const entries = new Map([[shell, await hash(path.join(root, shell))]]);
  async function visit(directory) {
    for (const entry of await readdir(path.join(root, directory), { withFileTypes: true })) {
      const relative = `${directory}/${entry.name}`;
      if (entry.isDirectory()) await visit(relative);
      else if (entry.isFile()) entries.set(relative, await hash(path.join(root, relative)));
      else throw new Error(`Unsupported payload entry: ${relative}`);
    }
  }
  const resources = ["gdal", "sidecar", "webview2-runtime"];
  for (const directory of resources) await visit(directory);
  const harnessDirectories = ["$PLUGINSDIR", "browser", "config"];
  for (const entry of await readdir(root, { withFileTypes: true })) {
    if (entry.name === shell || (entry.isDirectory() && [...resources, ...harnessDirectories].includes(entry.name))) continue;
    throw new Error(`Unexpected top-level payload entry: ${entry.name}`);
  }
  return entries;
}

const [before, after] = await Promise.all([inventory(base), inventory(target)]);
const differences = [...new Set([...before.keys(), ...after.keys()])]
  .filter((name) => before.get(name) !== after.get(name));
if (differences.length !== 1 || differences[0] !== updated || !before.has(updated) || !after.has(updated)) {
  throw new Error(`Use the full installer. Payload differences: ${differences.join(", ") || "(none)"}`);
}

await mkdir(path.dirname(archive), { recursive: true });
const staging = await mkdtemp(path.join(path.dirname(archive), ".legacy-update-"));
const names = ["manifest.json", "index.js", "Update-DbStudio.ps1"];
try {
  await writeFile(path.join(staging, names[0]), JSON.stringify({
    shellSha256: before.get(shell),
    baseSha256: before.get(updated),
    targetSha256: after.get(updated),
  }, null, 2));
  await copyFile(path.join(target, updated), path.join(staging, names[1]));
  await copyFile(new URL("./lib/Update-DbStudio.ps1", import.meta.url), path.join(staging, names[2]));
  execFileSync("tar.exe", ["-a", "-c", "-f", archive, "-C", staging, ...names], { stdio: "inherit" });
} finally {
  await Promise.all(names.map((name) => unlink(path.join(staging, name)).catch(() => undefined)));
  await rmdir(staging);
}
console.log(`Legacy update SHA-256 ${await hash(archive)}`);

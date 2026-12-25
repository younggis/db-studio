// Bundles the sidecar into a single JavaScript file plus the modules it
// needs at runtime.
//
// The sidecar is a Node program, so the bundle has to carry everything the
// program imports. Most of it bundles into one file, but the native drivers
// cannot: `oracledb` and `ssh2` ship a `.node` binary that the loader has to
// find on disk, so they are copied next to the bundle and left as external
// imports.
//
// The result is `dist/bundle/index.js` with a `dist/bundle/node_modules`
// directory beside it.
//
// `--legacy` builds the variant for the Windows Server 2012 R2 channel: the
// kernel cannot run Node 22, so that bundle targets Node 18 and replaces the
// built-in `node:sqlite` module with a shim over `better-sqlite3` (see
// `sqlite-legacy.mjs`).
import { build } from "esbuild";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "..", "..");
const legacy = process.argv.includes("--legacy");
// One output directory: both Tauri channels map it to `sidecar`, and a
// second mapping for the same target would make the MSI generator install
// every file twice (ICE30). The variant is chosen by the flag, not the path.
const outDir = path.join(here, "dist", "bundle");

fs.rmSync(outDir, { recursive: true, force: true });
fs.mkdirSync(outDir, { recursive: true });

// The workspace packages are referenced by name, so the bundler has to be
// told where they live.
const workspace = {
  "@db-studio/shared/ipc-contracts": path.join(root, "packages", "shared", "src", "ipc-contracts.ts"),
  "@db-studio/shared/schema-table-key": path.join(root, "packages", "shared", "src", "schema-table-key.ts"),
  "@db-studio/shared": path.join(root, "packages", "shared", "src", "index.ts"),
  "@db-studio/database": path.join(root, "packages", "database", "src", "index.ts"),
  "@db-studio/gis": path.join(root, "packages", "gis", "src", "index.ts"),
  "@db-studio/gis-agent": path.join(root, "packages", "gis-agent", "src", "index.ts"),
  "@db-studio/ai": path.join(root, "packages", "ai", "src", "index.ts"),
  "@db-studio/core": path.join(root, "packages", "core", "src", "index.ts"),
};

// The native drivers cannot be bundled: they ship a `.node` binary that the
// loader has to find on disk, so they are copied next to the bundle and
// left as external imports. `ssh2` is here for the same reason: it loads
// `cpu-features`, which is a native module.
const nativeDrivers = ["oracledb", "ssh2", "@duckdb/node-api"];

const result = await build({
  entryPoints: [path.join(here, "src", "index.ts")],
  outfile: path.join(outDir, "index.js"),
  bundle: true,
  platform: "node",
  target: legacy ? "node18" : "node22",
  format: "esm",
  sourcemap: false,
  minifyWhitespace: true,
  minifySyntax: true,
  minifyIdentifiers: true,
  external: legacy ? [...nativeDrivers, "better-sqlite3"] : nativeDrivers,
  alias: legacy
    ? { ...workspace, "node:sqlite": path.join(here, "sqlite-legacy.mjs") }
    : workspace,
  logLevel: "warning",
  metafile: true,
  // Several dependencies are CommonJS and call `require` at run time. In an
  // ES module there is no `require`, so one is created from the bundle's
  // own location: the modules it loads then resolve against the
  // `node_modules` copied next to the bundle.
  banner: {
    js: [
      "import { createRequire as __dbStudioCreateRequire } from 'node:module';",
      "const require = __dbStudioCreateRequire(import.meta.url);",
    ].join("\n"),
  },
});

const bundleSize = Object.entries(result.metafile.outputs)
  .filter(([file]) => file.endsWith(".js"))
  .reduce((total, [, meta]) => total + meta.bytes, 0);
console.log(`sidecar bundle (${legacy ? "legacy" : "modern"}): ${(bundleSize / 1024).toFixed(0)} KiB`);

// Copy the runtime dependencies that were left external.
//
// The workspace uses pnpm's isolated layout: a package's own dependencies
// live beside it under the store, so copying one package is not enough —
// its dependency tree has to be copied too, or the loader cannot resolve
// them once the bundle is on its own.
const copied = new Set();

function copyPackage(name) {
  if (copied.has(name)) return;
  copied.add(name);

  const source = findInStore(name)
    ?? [path.join(root, "packages", "database"), path.join(root, "packages", "core"), root]
      .map((base) => path.join(base, "node_modules", name))
      .find((candidate) => fs.existsSync(candidate));
  if (!source) {
    console.warn(`sidecar bundle: ${name} was not found`);
    return;
  }

  const target = path.join(outDir, "node_modules", name);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  // pnpm links the packages into the store, so the copy has to follow the
  // links: a symlink would point back into a directory that is not part
  // of the bundle.
  fs.cpSync(source, target, {
    recursive: true,
    dereference: true,
    filter: (entry) => {
      const relative = path.relative(source, entry);
      const top = relative.split(path.sep)[0];
      if (top === ".github" || top === "examples" || top === "test") return false;
      if (name === "oracledb" && top === "build") {
        const binary = path.basename(relative);
        if (/oracledb-.*\.node(?:-buildinfo\.txt)?$/.test(binary)) return binary.includes("-win32-x64.node");
      }
      return true;
    },
  });

  for (const dependency of Object.keys(readPackageDependencies(source))) {
    if (name === "@duckdb/node-bindings" && dependency.startsWith("@duckdb/node-bindings-") && dependency !== "@duckdb/node-bindings-win32-x64") {
      continue;
    }
    copyPackage(dependency);
  }
}

function readPackageDependencies(directory) {
  try {
    const manifest = JSON.parse(fs.readFileSync(path.join(directory, "package.json"), "utf8"));
    return {
      ...(manifest.dependencies ?? {}),
      ...(manifest.optionalDependencies ?? {}),
    };
  } catch {
    return {};
  }
}

const searchRoots = [
  path.join(root, "packages", "database"),
  path.join(root, "packages", "core"),
  root,
];
for (const name of nativeDrivers) copyPackage(name, searchRoots);
console.log(`sidecar runtime dependencies: ${[...copied].sort().join(", ") || "none"}`);

// Copy the Rust GIS native addon (`packages/gis/native/*.node`) when built so
// both modern (Node 22+) and legacy (Win2012R2 Node 18) bundles load it directly.
const gisNativeSource = path.join(root, "packages", "gis", "native");
if (fs.existsSync(gisNativeSource)) {
  const gisNativeTarget = path.join(outDir, "native");
  fs.mkdirSync(gisNativeTarget, { recursive: true });
  for (const entry of fs.readdirSync(gisNativeSource)) {
    if (!entry.endsWith(".node")) continue;
    fs.copyFileSync(path.join(gisNativeSource, entry), path.join(gisNativeTarget, entry));
  }
}

// Node decides whether a file is an ES module from the nearest
// package.json. Without one next to the bundle it reparses the file as
// CommonJS on every start, which prints a warning and costs time.
fs.writeFileSync(
  path.join(outDir, "package.json"),
  `${JSON.stringify({ type: "module", private: true }, null, 2)}\n`,
);

/**
 * Adds `better-sqlite3` to the legacy bundle.
 *
 * better-sqlite3 is not a workspace dependency: the modern packages use
 * Node's built-in SQLite. The legacy bundle therefore stages the published
 * package (JavaScript only) and then overwrites its native binary with the
 * Node 18 ABI prebuild. The prebuild is pinned by digest, because it comes
 * from a mirror rather than the project's own dependency tree.
 */
function stageLegacySqlite(target) {
  const cache = path.join(root, ".cache", "sidecar-sqlite");
  const modules = path.join(target, "node_modules");
  fs.mkdirSync(cache, { recursive: true });

  // Tarballs, not `npm install`: npm's own installer fails on this build
  // host ("Cannot read properties of null"), and the legacy bundle only
  // needs three small packages. `prebuild-install` is a dependency of the
  // package but is not loaded at run time, so it is not staged.
  const packages = [
    { name: "better-sqlite3", version: "11.10.0" },
    { name: "bindings", version: "1.5.0" },
    { name: "file-uri-to-path", version: "1.0.0" },
  ];
  for (const { name, version } of packages) {
    const directory = path.join(cache, "node_modules", name);
    if (fs.existsSync(directory)) continue;
    const archive = ensureTarball(cache, name, version);
    fs.mkdirSync(directory, { recursive: true });
    execFileSync("tar.exe", ["-xzf", archive, "-C", directory, "--strip-components=1"], { stdio: "inherit" });
  }

  for (const { name } of packages) {
    const source = path.join(cache, "node_modules", name);
    fs.cpSync(source, path.join(modules, name), {
      recursive: true,
      dereference: true,
      // The compiled SQLite binding includes the amalgamation. The source
      // tree and build recipe are only needed to build a new native binding.
      filter: (entry) => name !== "better-sqlite3"
        || !["deps", "src", "binding.gyp"].includes(path.relative(source, entry).split(path.sep)[0]),
    });
  }

  const prebuild = stagePrebuild(cache);
  if (prebuild) {
    const destination = path.join(modules, "better-sqlite3", "build", "Release");
    fs.mkdirSync(destination, { recursive: true });
    fs.copyFileSync(prebuild, path.join(destination, "better_sqlite3.node"));
  }
  // The Node runtime goes inside the bundle rather than through a second
  // resource mapping: two mappings into the same `sidecar` directory make the
  // MSI generator emit every sidecar file twice (ICE30).
  const node = path.join(root, "src-tauri", "node-runtime", "node.exe");
  if (fs.existsSync(node)) {
    fs.copyFileSync(node, path.join(target, "node.exe"));
  }
  verifyLegacySqlite(target);
}

/**
 * Returns a verified package tarball from the cache, fetching it with
 * `npm pack` when needed.
 *
 * npm's installer is unusable on this build host, but `npm pack` goes through
 * the registry client and its configured auth, so it is used as the fetcher.
 * A marker file records that the archive is complete: an interrupted download
 * must not be reused, or the bundler would stage a truncated package.
 */
function ensureTarball(cache, name, version) {
  const archive = path.join(cache, `${name}-${version}.tgz`);
  const marker = `${archive}.ok`;
  if (fs.existsSync(archive) && fs.existsSync(marker)) return archive;
  fs.rmSync(archive, { force: true });
  fs.rmSync(marker, { force: true });
  console.log(`sidecar bundle: fetching ${name}@${version}`);
  execFileSync("npm.cmd", ["pack", `${name}@${version}`, "--silent"], {
    cwd: cache,
    shell: true,
    stdio: "inherit",
  });
  if (!fs.existsSync(archive)) {
    throw new Error(`sidecar bundle: npm pack produced no archive for ${name}@${version}`);
  }
  fs.writeFileSync(marker, `${name}@${version}\n`);
  return archive;
}

const PREBUILD = {
  name: "better-sqlite3-v11.10.0-node-v108-win32-x64.tar.gz",
  // Node 18 (module ABI 108) x64 build, fetched from the npmmirror binary
  // mirror because the project's own package manager does not build it here.
  sha256: "ea9ed33cccc3052a0937182efbeab2e7095f2123328f97d98eb96509a7714d94",
  url: "https://registry.npmmirror.com/-/binary/better-sqlite3/v11.10.0/better-sqlite3-v11.10.0-node-v108-win32-x64.tar.gz",
};

function stagePrebuild(cache) {
  if (process.platform !== "win32") return undefined;
  const archive = path.join(cache, PREBUILD.name);
  const extracted = path.join(cache, "prebuild", "build", "Release", "better_sqlite3.node");
  const expected = (process.env.DBSTUDIO_SQLITE_PREBUILD_SHA256 || PREBUILD.sha256).toLowerCase();

  if (!fs.existsSync(extracted)) {
    if (!fs.existsSync(archive)) {
      console.log(`sidecar bundle: downloading ${PREBUILD.name}`);
      execFileSync("curl.exe", ["--fail", "--location", "--silent", "--show-error", "--output", archive, PREBUILD.url], {
        stdio: "inherit",
      });
    }
    const digest = createHash("sha256").update(fs.readFileSync(archive)).digest("hex");
    if (digest !== expected) {
      throw new Error(
        `sidecar bundle: ${PREBUILD.name} hashed ${digest}, expected ${expected}. ` +
          "Set DBSTUDIO_SQLITE_PREBUILD_SHA256 to accept a different build.",
      );
    }
    fs.rmSync(path.join(cache, "prebuild"), { recursive: true, force: true });
    fs.mkdirSync(path.join(cache, "prebuild"), { recursive: true });
    execFileSync("tar.exe", ["-xzf", archive, "-C", path.join(cache, "prebuild")], { stdio: "inherit" });
  }
  return fs.existsSync(extracted) ? extracted : undefined;
}

/** Proves the staged ABI actually loads in the Node runtime the bundle ships. */
function verifyLegacySqlite(target) {
  const node = path.join(root, "src-tauri", "node-runtime", "node.exe");
  if (!fs.existsSync(node)) {
    console.warn("sidecar bundle: no Node 18 runtime staged, skipping the SQLite load check");
    return;
  }
  // The shim is inlined into the bundle, so the check loads a copy that sits
  // where the bundled `node_modules` can satisfy its `better-sqlite3` import.
  const shim = path.join(target, "sqlite-legacy.mjs");
  fs.copyFileSync(path.join(here, "sqlite-legacy.mjs"), shim);
  const script = [
    "import { DatabaseSync } from './sqlite-legacy.mjs';",
    "const db = new DatabaseSync(':memory:');",
    "db.exec('CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT)');",
    "db.prepare('INSERT INTO t(name) VALUES (?)').run('ok');",
    "const row = db.prepare('SELECT id, name FROM t').get();",
    "if (row.id !== 1 || row.name !== 'ok') throw new Error('unexpected ' + JSON.stringify(row));",
    "db.close();",
    "console.log('legacy sqlite shim ok');",
  ].join("\n");
  execFileSync(node, ["--input-type=module", "--eval", script], { cwd: target, stdio: "inherit" });
  fs.rmSync(shim, { force: true });
}

/**
 * The pnpm store keeps every version of every package under
 * `node_modules/.pnpm/<name>@<version>/node_modules/<name>`, and a package
 * resolves its own dependencies through the sibling directories there.
 * A copied package that is not in the store layout has no way to find
 * them, so the store is searched as well.
 */
function findInStore(name) {
  const store = path.join(root, "node_modules", ".pnpm");
  if (!fs.existsSync(store)) return undefined;
  const prefix = `${name.replace("/", "+")}@`;
  for (const entry of fs.readdirSync(store)) {
    if (!entry.startsWith(prefix)) continue;
    const candidate = path.join(store, entry, "node_modules", name);
    if (fs.existsSync(candidate)) return candidate;
  }
  return undefined;
}

// Runs after every declaration below is initialised (PREBUILD is a const).
if (legacy) stageLegacySqlite(outDir);

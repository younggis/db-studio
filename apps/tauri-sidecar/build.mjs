// Bundles the sidecar into a single JavaScript file plus the modules it
// needs at runtime.
//
// The sidecar is a Node program and the Windows bundle runs it with the
// `node` on PATH, so the bundle has to carry everything the program
// imports. Most of it bundles into one file, but the native drivers cannot:
// `oracledb` and `better-sqlite3` ship a `.node` binary that the loader
// has to find on disk, so they are copied next to the bundle and left as
// external imports.
//
// The result is `dist/bundle/index.js` with a `dist/bundle/node_modules`
// directory beside it.
import { build } from "esbuild";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "..", "..");
const outDir = path.join(here, "dist", "bundle");

fs.rmSync(outDir, { recursive: true, force: true });
fs.mkdirSync(outDir, { recursive: true });

// The workspace packages are referenced by name, so the bundler has to be
// told where they live.
const workspace = {
  "@db-studio/shared": path.join(root, "packages", "shared", "src", "index.ts"),
  "@db-studio/database": path.join(root, "packages", "database", "src", "index.ts"),
  "@db-studio/gis": path.join(root, "packages", "gis", "src", "index.ts"),
  "@db-studio/ai": path.join(root, "packages", "ai", "src", "index.ts"),
  "@db-studio/core": path.join(root, "packages", "core", "src", "index.ts"),
};

// The native drivers cannot be bundled: they ship a `.node` binary that the
// loader has to find on disk, so they are copied next to the bundle and
// left as external imports. `ssh2` is here for the same reason: it loads
// `cpu-features`, which is a native module.
const nativeDrivers = ["oracledb", "ssh2"];

const result = await build({
  entryPoints: [path.join(here, "src", "index.ts")],
  outfile: path.join(outDir, "index.js"),
  bundle: true,
  platform: "node",
  target: "node22",
  format: "esm",
  sourcemap: false,
  external: nativeDrivers,
  alias: workspace,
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
console.log(`sidecar bundle: ${(bundleSize / 1024).toFixed(0)} KiB`);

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
  fs.cpSync(source, target, { recursive: true, dereference: true });

  for (const dependency of Object.keys(readPackageDependencies(source))) {
    copyPackage(dependency);
  }
}

function readPackageDependencies(directory) {
  try {
    const manifest = JSON.parse(fs.readFileSync(path.join(directory, "package.json"), "utf8"));
    return { ...(manifest.dependencies ?? {}) };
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

// Node decides whether a file is an ES module from the nearest
// package.json. Without one next to the bundle it reparses the file as
// CommonJS on every start, which prints a warning and costs time.
fs.writeFileSync(
  path.join(outDir, "package.json"),
  `${JSON.stringify({ type: "module", private: true }, null, 2)}\n`,
);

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

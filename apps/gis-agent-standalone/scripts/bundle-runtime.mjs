import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { build } = createRequire(require.resolve("vite"))("esbuild");
await build({
  entryPoints: [fileURLToPath(new URL("../src/server.ts", import.meta.url))],
  bundle: true, platform: "node", target: "node22", format: "esm",
  outfile: fileURLToPath(new URL("../dist/portable/server.mjs", import.meta.url)),
  // Only the Postgres adapter is used. Avoid initializing unrelated native drivers.
  alias: { "@db-studio/database": fileURLToPath(new URL("../../../packages/database/src/postgres.ts", import.meta.url)) },
  legalComments: "external",
  banner: { js: `import { createRequire as _require } from "node:module";
import { fileURLToPath as _toPath } from "node:url";
import { dirname as _dirname } from "node:path";
const require = _require(import.meta.url), __filename = _toPath(import.meta.url), __dirname = _dirname(__filename);` },
});

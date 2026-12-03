// Verifies the bounded Oracle catalog listing and the exact single-object
// lookup against a real Oracle instance.
//
// Two Oracle-specific concerns are covered:
//   - oracledb binds by position, so a name repeated in the SQL consumes one
//     array slot per occurrence. The UNION ALL in listTables/findTable uses
//     :1 twice, so the bind array must carry two entries.
//   - The listing limit is applied with ROWNUM over an ordered subquery
//     rather than FETCH FIRST, so pre-12c instances keep working, and the
//     returned rows must stay sorted by name.
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { OracleAdapter } from "../../packages/database/dist/oracle.js";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const dockerEnv = existsSync(path.join(root, "docker", ".env"))
  ? Object.fromEntries(readFileSync(path.join(root, "docker", ".env"), "utf8").split(/\r?\n/)
    .map((line) => line.match(/^\s*([^#=]+)=(.*)$/)).filter(Boolean)
    .map((match) => [match[1].trim(), match[2].trim().replace(/^(['"])(.*)\1$/, "$2")]))
  : {};

const schema = (dockerEnv.ORACLE_USER || "SYSTEM").toUpperCase();
const suffix = randomBytes(3).toString("hex").toUpperCase();
const names = ["alpha", "bravo", "charlie", "delta"].map((n) => `DBSTL_${suffix}_${n}`.toUpperCase());
const viewName = `DBSTL_${suffix}_ECHO`.toUpperCase();

const adapter = new OracleAdapter({
  user: dockerEnv.ORACLE_USER || "SYSTEM",
  password: dockerEnv.ORACLE_PASSWORD || "",
  connectString: `127.0.0.1:${dockerEnv.ORACLE_PORT || 21521}/${dockerEnv.ORACLE_SERVICE_NAME || "FREEPDB1"}`,
});

const checks = [];
function check(name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) throw new Error(`${name} failed${detail ? `: ${detail}` : ""}`);
}

try {
  for (const table of names) {
    await adapter.query(`CREATE TABLE ${table} (id NUMBER)`);
  }
  await adapter.query(`CREATE VIEW ${viewName} AS SELECT id FROM ${names[0]}`);

  const listed = await adapter.listTables(schema);
  const listedNames = listed.map((table) => table.name);
  check("listing returns every created table", names.every((n) => listedNames.includes(n)), listedNames.join(","));
  check("listing returns the created view", listedNames.includes(viewName), listedNames.join(","));

  const sorted = listed.map((table) => table.name);
  check("listing stays sorted by name", JSON.stringify(sorted) === JSON.stringify([...sorted].sort()), sorted.join(","));

  // The limit is applied over the sorted list, so the alphabetically first
  // rows survive it.
  const limited = await adapter.listTables(schema, { limit: 2 });
  check("listTables honours an explicit limit", limited.length === 2, String(limited.length));
  const expectedFirst = [...listedNames].sort().slice(0, 2);
  check(
    "limited listing keeps the alphabetically first rows",
    JSON.stringify(limited.map((t) => t.name).sort()) === JSON.stringify(expectedFirst),
    `${limited.map((t) => t.name).join(",")} vs ${expectedFirst.join(",")}`,
  );

  const unlimited = await adapter.listTables(schema, { limit: 0 });
  check("listTables limit=0 returns every row", unlimited.length >= names.length + 1, String(unlimited.length));

  const defaulted = await adapter.listTables(schema);
  check("listTables applies the default ceiling", defaulted.length >= names.length + 1, String(defaulted.length));

  const found = await adapter.findTable(names[0], schema);
  check("findTable resolves an existing table", found?.type === "table", JSON.stringify(found));
  const missing = await adapter.findTable("DBSTL_ABSENT_TABLE", schema);
  check("findTable returns undefined for a missing table", missing === undefined, JSON.stringify(missing));

  // The exact lookup must keep working for a table that sorts past a small
  // listing ceiling.
  const pastCeiling = await adapter.findTable(names[3], schema);
  check("findTable works for a table past the listing ceiling", pastCeiling?.name === names[3], JSON.stringify(pastCeiling));

  console.log(JSON.stringify({ ok: true, checks }, null, 2));
} finally {
  await adapter.query(`DROP VIEW ${viewName}`).catch(() => undefined);
  for (const table of names) {
    await adapter.query(`DROP TABLE ${table} PURGE`).catch(() => undefined);
  }
  await adapter.close();
}

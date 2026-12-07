// Partition-aware catalog listing against a real PostgreSQL server.
//
// Two kinds of child tables are covered:
//   - PostgreSQL 10+ declarative partitions (relispartition = true)
//   - traditional inheritance children recorded in pg_inherits
//
// The listing must hide both kinds, report the child count on the parent,
// and expose the children through listTablePartitions on demand. The exact
// lookup (findTable) must keep working for a table that sorts past the
// listing ceiling, because the ceiling must never turn into a false
// "table does not exist".
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { PostgresAdapter } from "../../packages/database/dist/postgres.js";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const dockerEnv = existsSync(path.join(root, "docker", ".env"))
  ? Object.fromEntries(readFileSync(path.join(root, "docker", ".env"), "utf8").split(/\r?\n/)
    .map((line) => line.match(/^\s*([^#=]+)=(.*)$/)).filter(Boolean)
    .map((match) => [match[1].trim(), match[2].trim().replace(/^(['"])(.*)\1$/, "$2")]))
  : {};
const testEnv = { ...dockerEnv, ...process.env };

const schema = `dbstudio_partcheck_${randomBytes(4).toString("hex")}`;
const childSchema = `${schema}_child`;
const adapter = new PostgresAdapter({
  host: "127.0.0.1",
  port: Number(testEnv.DBSTUDIO_POSTGIS_PORT || 25432),
  database: testEnv.DBSTUDIO_PG_DATABASE || "dbstudio_test",
  user: testEnv.DBSTUDIO_PG_USER || "dbstudio",
  password: testEnv.DBSTUDIO_PG_PASSWORD || "",
});

const checks = [];
function check(name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) throw new Error(`${name} failed${detail ? `: ${detail}` : ""}`);
}

try {
  await adapter.query(`CREATE SCHEMA ${schema}`);
  await adapter.query(`CREATE SCHEMA ${childSchema}`);

  // Declarative partitioning.
  await adapter.query(`CREATE TABLE ${schema}.orders (id int, region text) PARTITION BY RANGE (id)`);
  for (const [low, high] of [[0, 10], [10, 20], [20, 30]]) {
    await adapter.query(`CREATE TABLE ${schema}.orders_${low} PARTITION OF ${schema}.orders FOR VALUES FROM (${low}) TO (${high})`);
  }

  await adapter.query(`CREATE TABLE ${childSchema}.orders_30 PARTITION OF ${schema}.orders FOR VALUES FROM (30) TO (40)`);

  // Traditional inheritance shares the same catalog relationship.
  await adapter.query(`CREATE TABLE ${schema}.citus_parent (id int)`);
  await adapter.query(`CREATE TABLE ${schema}.citus_child_1 (id int) INHERITS (${schema}.citus_parent)`);
  await adapter.query(`CREATE TABLE ${schema}.citus_child_2 (id int) INHERITS (${schema}.citus_parent)`);

  await adapter.query(`CREATE TABLE ${schema}.plain_table (id int)`);
  await adapter.query(`CREATE VIEW ${schema}.plain_view AS SELECT id FROM ${schema}.plain_table`);

  const listed = await adapter.listTables(schema);
  const names = listed.map((table) => table.name).sort();
  check("listing excludes declarative partition children", !names.includes("orders_0"), names.join(","));
  check("listing excludes inheritance children", !names.includes("citus_child_1"), names.join(","));
  check("cross-schema partitions are hidden from the top-level listing", (await adapter.listTables(childSchema)).length === 0);
  check(
    "listing keeps only logical objects",
    JSON.stringify(names) === JSON.stringify(["citus_parent", "orders", "plain_table", "plain_view"]),
    names.join(","),
  );

  const orders = listed.find((table) => table.name === "orders");
  check("declarative parent reports children from both schemas", orders?.partitionCount === 4, String(orders?.partitionCount));
  const parent = listed.find((table) => table.name === "citus_parent");
  check("inheritance parent reports child count", parent?.partitionCount === 2, String(parent?.partitionCount));

  const partitions = await adapter.listTablePartitions("orders", schema);
  check("listTablePartitions returns the declarative children", partitions.length === 4, partitions.map((p) => p.name).join(","));
  check("listTablePartitions preserves the child schema", partitions.some((p) => p.schema === childSchema && p.name === "orders_30"));
  const shards = await adapter.listTablePartitions("citus_parent", schema);
  check("listTablePartitions returns the inheritance children", shards.length === 2, shards.map((p) => p.name).join(","));

  const found = await adapter.findTable("orders", schema);
  check("findTable resolves an existing table", found?.type === "table", JSON.stringify(found));
  const missing = await adapter.findTable("absent_table", schema);
  check("findTable returns undefined for a missing table", missing === undefined, JSON.stringify(missing));

  // The listing ceiling must not create false negatives.
  const limited = await adapter.listTables(schema, { limit: 1 });
  check("listTables honours an explicit limit", limited.length === 1, String(limited.length));
  const pastCeiling = await adapter.findTable("plain_table", schema);
  check("findTable works for a table past the listing ceiling", pastCeiling?.name === "plain_table", JSON.stringify(pastCeiling));

  // limit=0 removes the ceiling but never re-admits child tables: the
  // exclusion is a separate concern from the row limit, and re-admitting
  // children would double-count data (a parent SELECT already returns the
  // rows of all of its partitions).
  const unlimited = await adapter.listTables(schema, { limit: 0 });
  check("listTables limit=0 returns every logical object", unlimited.length === 4, String(unlimited.length));

  const defaulted = await adapter.listTables(schema);
  check("listTables applies the default ceiling", defaulted.length === 4, String(defaulted.length));

  console.log(JSON.stringify({ ok: true, serverVersion: (await adapter.testConnection()).serverVersion, checks }, null, 2));
} finally {
  await adapter.query(`DROP SCHEMA IF EXISTS ${childSchema} CASCADE`).catch(() => undefined);
  await adapter.query(`DROP SCHEMA IF EXISTS ${schema} CASCADE`).catch(() => undefined);
  await adapter.close();
}

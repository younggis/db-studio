import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { services } from "./sql-test-services.mjs";

const pg = services.postgres;
const schema = "preview_" + randomBytes(6).toString("hex");
await pg.query("CREATE SCHEMA " + schema);
try {
  await pg.query(`CREATE TABLE ${schema}.parent (id integer PRIMARY KEY);
    CREATE TABLE ${schema}.child (id int PRIMARY KEY, pid int REFERENCES ${schema}.parent(id));
    CREATE INDEX by_parent ON ${schema}.child(pid)`);
  const snapshot = await pg.readSchemaSnapshot(schema);
  const child = snapshot.tables.find(table => table.name === "child");
  assert.deepEqual(child.columns.map(col => col.name), ["id", "pid"]);
  assert.equal(child.foreignKeys[0].referencedTable, "parent");
  assert.deepEqual(child.indexes[0].columns, ["pid"]);
  assert.equal((await pg.tableSnapshot(schema, "child", false)).rowCount, null);
  assert.equal((await pg.tableSnapshot(schema, "child")).rowCount, 0);
  assert.equal((await services.oracle.tableSnapshot("SYS", "DUAL")).rowCount, 1);
} finally {
  await pg.query("DROP SCHEMA " + schema + " CASCADE");
}

const queries = {
  postgres: "SELECT * FROM generate_series(1, 1000000)",
  oracle: "SELECT LEVEL AS id FROM dual CONNECT BY LEVEL <= 1000000",
  sqlite: "SELECT a.value FROM json_each(?) a CROSS JOIN json_each(?) b",
};
const data = JSON.stringify(Array.from({length: 1000}, (_, i) => i));
for (const [engine, sql] of Object.entries(queries)) {
  const start = performance.now();
  const result = await services[engine].query(sql, engine === "sqlite" ? [data, data] : [], {preview: true});
  console.log(engine, Math.round(performance.now() - start), "ms", result.rows.length, result.preview?.hasMore);
  assert.equal(result.rows.length, 1000);
  assert.equal(result.preview?.hasMore, true);
}
const interval = Number(process.env.SOAK_INTERVAL_MS ?? 500);
const start = Date.now();
let rounds = 0;
do {
  if (interval > 0) await new Promise(resolve => setTimeout(resolve, interval));
  const results = await Promise.all(Object.values(services).map(service =>
    service.query("SELECT 1 AS id" + (service === services.oracle ? " FROM dual" : ""), [], {preview:true})));
  assert.ok(results.every(result => result.rows.length === 1));
  if (++rounds % (interval ? 20 : 500) === 0) {
    global.gc?.();
    console.log({rounds, heap: process.memoryUsage().heapUsed, rss: process.memoryUsage().rss,
      sockets: process.getActiveResourcesInfo().filter(t => t === "TCPSocketWrap").length});
  }
} while (Date.now() - start < Number(process.env.SOAK_MS ?? 1000));
console.log({rounds, interval, elapsedMs: Date.now() - start});

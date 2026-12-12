import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { mkdtemp, readdir, rm, rmdir, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { services } from "./sql-test-services.mjs";

const rowCount = 900;
const batchSize = 128;
const queries = {
  postgres: `SELECT value AS id FROM generate_series(1, ${rowCount}) AS value`,
  mysql: `WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM seq WHERE id < ${rowCount}) SELECT id FROM seq`,
  mariadb: `WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM seq WHERE id < ${rowCount}) SELECT id FROM seq`,
  sqlserver: `WITH seq AS (SELECT CAST(1 AS INT) AS id UNION ALL SELECT id + 1 FROM seq WHERE id < ${rowCount}) SELECT id FROM seq OPTION (MAXRECURSION 0)`,
  oracle: `SELECT LEVEL AS id FROM dual CONNECT BY LEVEL <= ${rowCount}`,
  sqlite: `WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM seq WHERE id < ${rowCount}) SELECT id FROM seq`,
};

function idFrom(row) {
  const key = Object.keys(row).find((name) => name.toLowerCase() === "id");
  assert.ok(key, "streamed row contains the id column");
  return Number(row[key]);
}

const exportDir = await mkdtemp(path.join(tmpdir(), "dbstudio-sql-export-"));
const results = [];
try {
  for (const [engine, service] of Object.entries(services)) {
    console.error(`Checking ${engine} query stream...`);
    const duplicate = "SELECT 1 AS x, 2 AS x" + (engine === "oracle" ? " FROM dual" : "");
    function verifyColumns(result) {
      assert.deepEqual(result.columns.map(name => name.toLowerCase()), ["x", "x_1"], engine);
      assert.deepEqual(result.columns.map(name => Number(result.rows[0][name])), [1, 2], engine);
    }
    verifyColumns(await service.query(duplicate));
    verifyColumns(await service.query(duplicate, [], {preview: true}));
    for await (const batch of service.queryStream(duplicate)) verifyColumns(batch);
    const batches = [];
    for await (const batch of service.queryStream(queries[engine], [], { batchSize })) {
      assert.ok(batch.rows.length <= batchSize, `${engine}: batch size is bounded`);
      assert.equal(batch.rowCount, batch.rows.length, `${engine}: batch row count is accurate`);
      assert.ok(batch.columns.some((column) => typeof column === "string" && column.toLowerCase() === "id"), `${engine}: id column metadata is present`);
      batches.push(batch);
    }
    const ids = batches.flatMap((batch) => batch.rows.map(idFrom));
    assert.equal(ids.length, rowCount, `${engine}: all generated rows are returned`);
    assert.deepEqual(ids, Array.from({ length: rowCount }, (_, index) => index + 1), `${engine}: row order is preserved`);
    assert.equal(batches.length, Math.ceil(rowCount / batchSize), `${engine}: rows are delivered in bounded batches`);

    const controller = new AbortController();
    const iterator = service.queryStream(queries[engine], [], { batchSize, signal: controller.signal })[Symbol.asyncIterator]();
    const first = await iterator.next();
    assert.equal(first.done, false, `${engine}: cancellation query yields an initial batch`);
    assert.equal(first.value.rows.length, batchSize, `${engine}: initial cancellation batch has expected size`);
    controller.abort();
    await assert.rejects(iterator.next(), undefined, `${engine}: cancellation rejects the active query stream`);
    const output = path.join(exportDir, `${engine}.ndjson`);
    assert.equal(await service.exportQueryNdjson(output, queries[engine], []), rowCount);
    const exportedIds = readFileSync(output, "utf8").trimEnd().split("\n").map((line) => idFrom(JSON.parse(line)));
    assert.deepEqual(exportedIds, ids, `${engine}: exported rows match the stream`);
    results.push({ engine, streamedRows: ids.length, batches: batches.length, cancelledAfter: first.value.rows.length, exportedRows: exportedIds.length });
  }

  const preserved = path.join(exportDir, "preserved.ndjson");
  await writeFile(preserved, "existing file\n", "utf8");
  await assert.rejects(services.postgres.exportQueryNdjson(preserved, "SELECT 1; SELECT 2", []), /multiple commands/);
  assert.equal(readFileSync(preserved, "utf8"), "existing file\n");
  const started = performance.now();
  await assert.rejects(services.postgres.exportQueryNdjson(
    preserved, "SELECT pg_sleep(30)", [], AbortSignal.timeout(1000),
  ));
  assert.ok(performance.now() - started < 10_000, "Cancellation must interrupt the fetch in progress");
  assert.equal(readFileSync(preserved, "utf8"), "existing file\n");
  assert.ok(!(await readdir(exportDir)).some((name) => name.startsWith(".dbstudio-")), "Failed exports left temporary files");
} finally {
  for (const name of await readdir(exportDir)) await rm(path.join(exportDir, name), { force: true });
  await rmdir(exportDir);
}

console.log(JSON.stringify({ ok: true, engineCount: results.length, rowCount, batchSize, results }, null, 2));

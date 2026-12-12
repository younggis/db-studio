import { serve } from "./server.js";

import { isMainThread, parentPort, workerData } from "node:worker_threads";
import { CoreService } from "@db-studio/core";

if (!isMainThread && workerData?.kind === "sqlite-preview") {
  const { path, sql, parameters } = workerData;
  const controller = new AbortController();
  parentPort!.on("message", () => controller.abort());
  CoreService.fromSqliteConfig({path}).query(sql, parameters, {preview: true, deferLargeCells: workerData.deferLargeCells, signal: controller.signal})
    .then(result => parentPort!.postMessage({result}), error => parentPort!.postMessage({error: String(error.message)}))
    .finally(() => parentPort!.close());
} else serve().catch((error: unknown) => {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
});

import type { Writable } from "node:stream";
import { type QueryResultBatch } from "@db-studio/shared";
export declare function writeQueryResultNdjsonStream(batches: AsyncIterable<QueryResultBatch>, output: Writable, signal?: AbortSignal): Promise<number>;
//# sourceMappingURL=query-ndjson.d.ts.map
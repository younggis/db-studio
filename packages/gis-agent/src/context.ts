import type { AgentToolMessage } from "./types.js";

const WKT_GEOMETRY = /^\s*(?:SRID\s*=\s*\d+\s*;\s*)?(POINT|LINESTRING|POLYGON|MULTIPOINT|MULTILINESTRING|MULTIPOLYGON|GEOMETRYCOLLECTION)\b/i;
const SECRET_KEY = /(api[-_]?key|password|passwd|pwd|secret|token|authorization|private[-_]?key|connection[-_]?string|credential)/i;

function countCoordinates(value: unknown): number {
  if (!Array.isArray(value)) return 0;
  if (value.length >= 2 && value.every((item) => typeof item === "number")) return 1;
  let total = 0;
  for (const item of value) total += countCoordinates(item);
  return total;
}

/** Replaces a geometry value with a lightweight, coordinate-free summary. */
export function summarizeGeometry(value: unknown): string {
  if (value === null || value === undefined) return "null";
  if (typeof value === "string") {
    const match = WKT_GEOMETRY.exec(value);
    if (match) {
      const numbers = value.match(/[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/g) ?? [];
      const vertices = Math.max(1, Math.floor(numbers.length / 2));
      return `${match[1]!.toUpperCase()}(${vertices} vertices)`;
    }
    return value.slice(0, 80);
  }
  if (typeof value === "object") {
    const record = value as Record<string, unknown>;
    if (typeof record.type === "string") {
      let vertices = 0;
      if (record.coordinates !== undefined) vertices = countCoordinates(record.coordinates);
      else if (Array.isArray(record.geometries)) {
        for (const child of record.geometries) {
          const summary = summarizeGeometry(child);
          const count = /\((\d+) vertices\)/.exec(summary)?.[1];
          if (count) vertices += Number(count);
        }
      }
      return `${record.type}(${Math.max(1, vertices)} vertices)`;
    }
  }
  return "[geometry omitted]";
}

export interface ModelSanitizeOptions {
  maxStringLength?: number;
  maxArrayLength?: number;
  maxDepth?: number;
}

const GEOMETRY_KEYS = new Set([
  "geometry", "geom", "wkb", "wkb_hex", "geometry_wkb", "coordinates", "geom_geojson", "geometry_geojson",
]);

/** Recursively redacts secrets, strips geometry coordinates and truncates long values for LLM context. */
export function sanitizeValueForModel(value: unknown, options: ModelSanitizeOptions = {}, depth = 0): unknown {
  const maxStringLength = options.maxStringLength ?? 2_000;
  const maxArrayLength = options.maxArrayLength ?? 100;
  const maxDepth = options.maxDepth ?? 6;
  if (depth > maxDepth) return "[truncated]";
  if (value === null || value === undefined) return value;
  if (typeof value === "string") {
    if (WKT_GEOMETRY.test(value)) return summarizeGeometry(value);
    return value.length > maxStringLength ? `${value.slice(0, maxStringLength)}…[truncated]` : value;
  }
  if (typeof value === "number" || typeof value === "boolean") return value;
  if (typeof value === "bigint") return value.toString();
  if (Array.isArray(value)) {
    const items = value.slice(0, maxArrayLength).map((item) => sanitizeValueForModel(item, options, depth + 1));
    if (value.length > maxArrayLength) items.push(`[${value.length - maxArrayLength} more items]`);
    return items;
  }
  if (typeof value === "object") {
    const record = value as Record<string, unknown>;
    if (typeof record.type === "string" && (Array.isArray(record.coordinates) || Array.isArray(record.geometries))) {
      return summarizeGeometry(record);
    }
    const output: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(record)) {
      if (SECRET_KEY.test(key)) {
        output[key] = "[redacted]";
      } else if (GEOMETRY_KEYS.has(key.toLowerCase())) {
        output[key] = summarizeGeometry(entry);
      } else {
        output[key] = sanitizeValueForModel(entry, options, depth + 1);
      }
    }
    return output;
  }
  if (value instanceof Uint8Array) return `[binary ${value.byteLength} bytes]`;
  return String(value).slice(0, maxStringLength);
}

/** Keeps only a small attribute sample and strips geometry payloads for model context. */
export function sanitizePreviewForModel(preview: Record<string, unknown>, maxRows = 10): Record<string, unknown> {
  const rows = Array.isArray(preview.rows) ? preview.rows.slice(0, maxRows) : [];
  const warnings = Array.isArray(preview.warnings) ? preview.warnings.map(String) : [];
  return {
    layer: preview.layer,
    featureCount: preview.featureCount,
    fields: sanitizeValueForModel(preview.fields ?? []),
    rows: sanitizeValueForModel(rows),
    geometryFeatures: Array.isArray(preview.features)
      ? preview.features.slice(0, Math.min(3, maxRows)).map((feature) => {
        const geometry = (feature as { geometry?: unknown })?.geometry;
        return summarizeGeometry(geometry);
      })
      : [],
    warnings: sanitizeValueForModel(warnings),
    encodingUncertain: preview.requiresUserChoice === true,
    ...(preview.encodingIssue !== undefined
      ? { encodingIssue: sanitizeValueForModel(preview.encodingIssue) }
      : {}),
  };
}

function encodingIssueFromError(error: unknown): unknown {
  let cursor: unknown = error;
  for (let depth = 0; cursor && typeof cursor === "object" && depth < 5; depth += 1) {
    const record = cursor as { code?: unknown; issue?: unknown; encodingIssue?: unknown; cause?: unknown };
    const issue = record.encodingIssue ?? record.issue;
    if (
      issue
      && typeof issue === "object"
      && (record.code === "garbled-text-blocked"
        || (issue as { code?: unknown }).code === "garbled-text-blocked")
    ) {
      return issue;
    }
    cursor = record.cause;
  }
  return undefined;
}

/** Preserves the structured garbled-text issue for model-driven confirmation retries. */
export function serializeToolError(error: unknown, message: string): string {
  const encodingIssue = encodingIssueFromError(error);
  return JSON.stringify(encodingIssue ? { error: message, encodingIssue } : { error: message });
}

function extractCompactFields(text: string): string {
  let parsed: unknown;
  try { parsed = JSON.parse(text); } catch {
    return text.slice(0, 480);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return text.slice(0, 480);
  const record = parsed as Record<string, unknown>;
  const summary: Record<string, unknown> = {};
  const pick = (source: Record<string, unknown>, keys: string[]) => {
    for (const key of keys) {
      if (source[key] !== undefined) summary[key] = source[key];
    }
  };
  pick(record, [
    "handleId", "outputHandle", "summary", "layer", "crs", "crsCode", "featureCount", "geometryType",
    "bbox", "warnings", "error", "status", "issueCount", "rowCount", "columns", "rows",
  ]);
  if (Array.isArray(summary.rows)) summary.rows = summary.rows.slice(0, 3);
  const serialized = sanitizeValueForModel(summary, { maxStringLength: 240, maxArrayLength: 8, maxDepth: 3 });
  const textOut = JSON.stringify(serialized);
  return textOut.length > 700 ? `${textOut.slice(0, 700)}…[compact]` : textOut;
}

/**
 * After `maxRounds` tool rounds, older tool outputs are folded into compact
 * summaries that retain handle IDs, CRS and warnings while preserving the
 * assistant/tool call structure required by OpenAI-compatible APIs.
 */
export function trimToolHistory(messages: AgentToolMessage[], maxRounds = 6): AgentToolMessage[] {
  const callRound = new Map<string, number>();
  let round = 0;
  for (const message of messages) {
    if (message.role === "assistant" && Array.isArray(message.tool_calls) && message.tool_calls.length > 0) {
      round += 1;
      for (const call of message.tool_calls) callRound.set(call.id, round);
    }
  }
  if (round <= maxRounds) return messages;
  const cutoff = round - maxRounds;
  return messages.map((message) => {
    if (message.role !== "tool") return message;
    const messageRound = callRound.get(message.tool_call_id) ?? 0;
    if (messageRound > cutoff) return message;
    return {
      ...message,
      content: `[compacted round ${messageRound}] ${extractCompactFields(message.content)}`,
    };
  });
}

/** Produces a short system prompt describing the active session scope without local paths. */
export function buildScopeContext(scope: {
  activeInputs: Array<{ handleId: string; displayName: string; metadata: { driver: string; geometryType: string; featureCount: number; crsCode: string | null; crsUnit: string; bbox: [number, number, number, number] | null; fields: Array<{ name: string; type: string }> } }>;
  tempLayers: Array<{ handleId: string; displayName: string; metadata: { driver: string; geometryType: string; featureCount: number; crsCode: string | null; crsUnit: string; bbox: [number, number, number, number] | null; fields: Array<{ name: string; type: string }> } }>;
  authorizedConnections: Record<string, { mode: string; allowedSchemas?: string[] }>;
  allowOverwrite: boolean;
  allowedOutputDir: string;
  sessionTempDir: string;
}): string {
  const formatHandle = (handle: {
    handleId: string;
    displayName: string;
    metadata: { driver: string; geometryType: string; featureCount: number; crsCode: string | null; crsUnit: string; bbox: [number, number, number, number] | null; fields: Array<{ name: string; type: string }>; raster?: { width: number; height: number; bandCount: number } };
  }) => {
    const { metadata } = handle;
    const fields = metadata.fields.map((field) => `${field.name}:${field.type}`).join(", ");
    const bbox = metadata.bbox ? `bbox=[${metadata.bbox.map((n) => Number(n.toFixed(6))).join(",")}]` : "bbox=none";
    const summary = metadata.raster
      ? `raster ${metadata.raster.width}x${metadata.raster.height}, ${metadata.raster.bandCount} band(s)`
      : `${metadata.featureCount} features`;
    return `${handle.handleId} | ${handle.displayName} | ${metadata.driver} | ${metadata.geometryType} | ${summary} | CRS=${metadata.crsCode ?? "missing"} (${metadata.crsUnit}) | ${bbox} | fields=[${fields}]`;
  };
  const lines = [
    "## Active GIS session scope",
    `Active input layers (${scope.activeInputs.length}):`,
    ...(scope.activeInputs.length ? scope.activeInputs.map(formatHandle) : ["(none selected - only knowledge questions are allowed; refuse data operations)"]),
    `Temporary layers (${scope.tempLayers.length}):`,
    ...(scope.tempLayers.length ? scope.tempLayers.map(formatHandle) : ["(none)"]),
    "Authorized database connections (credentials are injected by the sidecar; never ask for or emit passwords):",
    ...(Object.entries(scope.authorizedConnections).map(([id, access]) =>
      `- connectionId=${id}, mode=${access.mode}${access.allowedSchemas?.length ? `, schemas=${access.allowedSchemas.join(",")}` : ""}`)),
    `allowOverwrite=${scope.allowOverwrite}. Output sandbox and temp workspace are enforced by ScopeGuard.`,
    "Rules: only reference layers by handle IDs (L1, T1...). Never propose shell commands, local filesystem paths, or raw database credentials. " +
      "Use gis_* tools for all inspection, preprocessing, spatial analysis and exports. For L3 exports/imports, present the confirmation card and wait for approval.",
  ];
  return lines.join("\n");
}

import { existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, statSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  crsUnitOf,
  sanitizeGdalLogText,
  type GisDatasetInfo,
  type GisRasterInfo,
} from "@db-studio/gis";
import { publicHandle, type DatasetHandle, type DatasetHandleId, type DatasetHandleMetadata, type SessionScope, type SessionScopeSummary } from "./types.js";

export class ScopeViolationError extends Error {
  constructor(message: string, readonly code: string) {
    super(message);
    this.name = "ScopeViolationError";
  }
}

const SECRET_KEY = /(api[-_]?key|password|passwd|pwd|secret|token|authorization|private[-_]?key|connection[-_]?string|credential)/i;

const COMPANION_SUFFIXES: Record<string, string[]> = {
  ".shp": [".dbf", ".shx", ".prj", ".cpg", ".qix", ".sbn", ".sbx", ".shp.xml"],
  ".tab": [".dat", ".map", ".id", ".ind"],
  ".gpkg": ["-wal", "-shm", "-journal"],
  ".sqlite": ["-wal", "-shm", "-journal"],
  ".mif": [".mid"],
  ".csv": [".csvt", ".prj"],
};

/** Lists existing companion files that must stay whitelisted with the selected source. */
export function companionPathsFor(filePath: string): string[] {
  const resolved = path.resolve(filePath);
  if (!existsSync(resolved)) return [];
  const directory = path.dirname(resolved);
  const extension = path.extname(resolved).toLowerCase();
  const suffixKind = extension === ".gpkg" || extension === ".sqlite" ? extension : extension;
  const suffixes = COMPANION_SUFFIXES[extension] ?? COMPANION_SUFFIXES[suffixKind];
  if (!suffixes) return [];
  let entries: string[];
  try { entries = readdirSync(directory); } catch { return []; }
  const base = extension === ".gpkg" || extension === ".sqlite"
    ? path.basename(resolved)
    : path.basename(resolved, extension);
  const allowed = new Set(suffixes);
  const companions: string[] = [];
  for (const entry of entries) {
    const lower = entry.toLowerCase();
    let suffix: string | null = null;
    if (extension === ".gpkg" || extension === ".sqlite") {
      for (const candidate of suffixes) {
        if (lower === `${base.toLowerCase()}${candidate}`) suffix = candidate;
      }
    } else {
      const baseLower = base.toLowerCase();
      if (lower.startsWith(baseLower)) {
        const rest = lower.slice(baseLower.length);
        if (allowed.has(rest)) suffix = rest;
      }
    }
    if (suffix) {
      const candidatePath = path.resolve(directory, entry);
      if (candidatePath !== resolved) companions.push(candidatePath);
    }
  }
  return companions;
}

export function defaultAllowedOutputDir(inputFiles: readonly string[]): string {
  const first = inputFiles.find((file) => typeof file === "string" && file.trim());
  if (!first) return path.join(os.tmpdir(), "dbstudio-gis-exports");
  const resolved = path.resolve(first);
  const directory = path.dirname(resolved);
  const base = path.basename(resolved, path.extname(resolved));
  return path.join(directory, `${base}-export`);
}

/** Builds a DatasetHandle from GdalService.inspect output (resolvedPath is internal). */
export function datasetHandleFromInfo(
  handleId: DatasetHandleId,
  kind: DatasetHandle["kind"],
  filePath: string,
  info: GisDatasetInfo,
  layerName?: string,
): DatasetHandle {
  const layer = layerName
    ? info.layers.find((candidate) => candidate.name === layerName)
    : info.layers[0];
  if (!layer) {
    throw new Error(`Layer '${layerName ?? "(default)"}' was not found in ${path.basename(filePath)}.`);
  }
  const extent = layer.extent;
  const metadata: DatasetHandleMetadata = {
    driver: info.driver || info.format || "Unknown",
    geometryType: layer.geometryType ?? "Unknown",
    featureCount: layer.featureCount ?? 0,
    crsCode: layer.crs,
    crsUnit: crsUnitOf(layer.crs),
    bbox: extent ? [extent.minX, extent.minY, extent.maxX, extent.maxY] : null,
    ...(info.encoding?.detectedEncoding ? { encoding: info.encoding.detectedEncoding } : {}),
    fields: layer.fields.map((field) => ({
      name: field.name,
      type: field.type,
      ...(field.width !== undefined ? { width: field.width } : {}),
    })),
  };
  const resolvedPath = path.resolve(filePath);
  return {
    handleId,
    kind,
    displayName: path.basename(filePath),
    resolvedPath,
    companionPaths: companionPathsFor(resolvedPath),
    layerName: layer.name,
    metadata,
  };
}

export function datasetHandleFromRasterInfo(
  handleId: DatasetHandleId,
  kind: DatasetHandle["kind"],
  filePath: string,
  info: GisRasterInfo,
  layerName?: string,
): DatasetHandle {
  const extent = info.extent;
  const metadata: DatasetHandleMetadata = {
    driver: info.driver || info.format || "Raster",
    geometryType: "Raster",
    featureCount: 0,
    crsCode: info.crs,
    crsUnit: crsUnitOf(info.crs),
    bbox: extent ? [extent.minX, extent.minY, extent.maxX, extent.maxY] : null,
    fields: [],
    raster: {
      width: info.width,
      height: info.height,
      bandCount: info.bandCount,
      bands: info.bands.map((band) => ({
        band: band.band,
        type: band.type,
        colorInterpretation: band.colorInterpretation,
        noDataValue: band.noDataValue ?? null,
      })),
      pixelSize: info.pixelSize ?? null,
    },
  };
  const resolvedPath = path.resolve(filePath);
  return {
    handleId,
    kind,
    displayName: path.basename(filePath),
    resolvedPath,
    companionPaths: companionPathsFor(resolvedPath),
    ...(layerName ? { layerName } : {}),
    metadata,
  };
}

export function isRasterHandle(handle: Pick<DatasetHandle, "metadata">): boolean {
  return Boolean(handle.metadata.raster) || handle.metadata.geometryType === "Raster";
}

export interface CreateScopeOptions {
  sessionId?: string;
  activeInputs?: DatasetHandle[];
  allowedOutputDir?: string;
  sessionTempDir?: string;
  authorizedConnections?: SessionScope["authorizedConnections"];
  allowOverwrite?: boolean;
}

export function createSessionScope(options: CreateScopeOptions = {}): SessionScope {
  const sessionId = options.sessionId?.trim() || `gis-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  const sessionTempDir = path.resolve(options.sessionTempDir ?? mkdtempSync(path.join(os.tmpdir(), "dbstudio-gis-session-")));
  mkdirSync(sessionTempDir, { recursive: true });
  const allowedOutputDir = path.resolve(options.allowedOutputDir ?? path.join(sessionTempDir, "exports"));
  mkdirSync(allowedOutputDir, { recursive: true });
  const activeInputs = new Map<DatasetHandleId, DatasetHandle>();
  for (const handle of options.activeInputs ?? []) activeInputs.set(handle.handleId, handle);
  return {
    sessionId,
    createdAt: new Date().toISOString(),
    activeInputs,
    tempLayers: new Map(),
    allowedOutputDir,
    sessionTempDir,
    authorizedConnections: options.authorizedConnections ?? {},
    allowOverwrite: options.allowOverwrite ?? false,
  };
}

export function buildScopeSummary(scope: SessionScope, options: { autoApproveTempSteps?: boolean } = {}): SessionScopeSummary {
  return {
    sessionId: scope.sessionId,
    createdAt: scope.createdAt,
    activeInputs: [...scope.activeInputs.values()].map(publicHandle),
    tempLayers: [...scope.tempLayers.values()].map(publicHandle),
    allowedOutputDir: scope.allowedOutputDir,
    sessionTempDir: scope.sessionTempDir,
    authorizedConnections: { ...scope.authorizedConnections },
    allowOverwrite: scope.allowOverwrite,
    ...(options.autoApproveTempSteps !== undefined ? { autoApproveTempSteps: options.autoApproveTempSteps } : {}),
  };
}

function nearestExistingRealPath(candidate: string): string {
  let current = path.resolve(candidate);
  const remainder: string[] = [];
  while (!existsSync(current)) {
    const parent = path.dirname(current);
    if (parent === current) break;
    remainder.unshift(path.basename(current));
    current = parent;
  }
  let real = current;
  try { real = realpathSync.native(current); } catch { /* keep resolved path */ }
  return remainder.length ? path.join(real, ...remainder) : real;
}

function isWithinDirectory(root: string, candidate: string): boolean {
  const relative = path.relative(root, candidate);
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
}

/**
 * Enforces the four ScopeGuard boundaries: input handle whitelist + GIS
 * companions, output sandbox + no-overwrite, authorized connection IDs, and
 * template-only SQL/command capability (no shell/fs tools registered).
 */
export class ScopeGuard {
  constructor(readonly scope: SessionScope) {}

  resolveHandle(handleId: string): DatasetHandle {
    const handle = this.scope.activeInputs.get(handleId as DatasetHandleId)
      ?? this.scope.tempLayers.get(handleId as DatasetHandleId);
    if (!handle) {
      const known = [...this.scope.activeInputs.keys(), ...this.scope.tempLayers.keys()];
      throw new ScopeViolationError(
        `Unknown dataset handle '${handleId}'. Allowed handles: ${known.join(", ") || "(none selected)"}.`,
        "UNKNOWN_HANDLE",
      );
    }
    return handle;
  }

  resolveLocalPath(handleId: string): string {
    const handle = this.resolveHandle(handleId);
    if (!handle.resolvedPath) {
      throw new ScopeViolationError(`Handle '${handleId}' has no local file path.`, "NOT_LOCAL_FILE");
    }
    return this.assertReadableInputPath(handle.resolvedPath);
  }

  assertReadableInputPath(candidatePath: string): string {
    const resolved = path.resolve(candidatePath);
    const allowed = new Set<string>();
    for (const handle of [...this.scope.activeInputs.values(), ...this.scope.tempLayers.values()]) {
      if (!handle.resolvedPath) continue;
      allowed.add(path.resolve(handle.resolvedPath));
      for (const companion of handle.companionPaths ?? []) allowed.add(path.resolve(companion));
      // Companion files may be created after registration (e.g. WAL sidecars).
      for (const companion of companionPathsFor(handle.resolvedPath)) allowed.add(companion);
    }
    if (!allowed.has(resolved)) {
      throw new ScopeViolationError(
        `Path is outside the active GIS handle whitelist: ${path.basename(resolved)}.`,
        "PATH_NOT_WHITELISTED",
      );
    }
    return resolved;
  }

  assertPathWithin(root: string, candidate: string, label: string): string {
    if (typeof candidate !== "string" || !candidate.trim() || /[\u0000-\u001f\u007f]/.test(candidate)) {
      throw new ScopeViolationError(`${label} is empty or contains control characters.`, "INVALID_PATH");
    }
    const resolvedRoot = path.resolve(root);
    const resolvedCandidate = path.resolve(candidate);
    if (!isWithinDirectory(resolvedRoot, resolvedCandidate)) {
      throw new ScopeViolationError(`${label} escapes the permitted sandbox directory.`, "PATH_OUTSIDE_SANDBOX");
    }
    const realRoot = nearestExistingRealPath(resolvedRoot);
    const realCandidate = nearestExistingRealPath(resolvedCandidate);
    if (!isWithinDirectory(realRoot, realCandidate)) {
      throw new ScopeViolationError(`${label} resolves through a symbolic link outside the permitted sandbox.`, "SYMLINK_ESCAPE");
    }
    return resolvedCandidate;
  }

  assertOutputPathAllowed(candidatePath: string): string {
    const resolved = path.resolve(candidatePath);
    const allowed = isWithinDirectory(path.resolve(this.scope.allowedOutputDir), resolved)
      || isWithinDirectory(path.resolve(this.scope.sessionTempDir), resolved);
    if (!allowed) {
      throw new ScopeViolationError(
        "Output path must stay inside allowedOutputDir or the session temporary directory.",
        "OUTPUT_OUTSIDE_SANDBOX",
      );
    }
    if (isWithinDirectory(path.resolve(this.scope.allowedOutputDir), resolved)) {
      return this.assertPathWithin(this.scope.allowedOutputDir, resolved, "Output path");
    }
    return this.assertPathWithin(this.scope.sessionTempDir, resolved, "Temporary output path");
  }

  /** Resolves an export filename/path inside allowedOutputDir with no-overwrite protection. */
  resolveExportPath(requested: string, options: { allowOverwrite?: boolean; uniqueIfExists?: boolean } = {}): string {
    if (typeof requested !== "string" || !requested.trim()) {
      throw new ScopeViolationError("Output filename is required.", "INVALID_PATH");
    }
    const raw = requested.trim();
    const candidate = path.isAbsolute(raw) ? path.resolve(raw) : path.resolve(this.scope.allowedOutputDir, raw);
    this.assertPathWithin(this.scope.allowedOutputDir, candidate, "Export path");
    if (!existsSync(candidate)) return candidate;
    if (options.allowOverwrite || this.scope.allowOverwrite) return candidate;
    if (options.uniqueIfExists === false) {
      throw new ScopeViolationError(
        `Target file already exists and overwrite is disabled: ${path.basename(candidate)}.`,
        "OUTPUT_EXISTS",
      );
    }
    const directory = path.dirname(candidate);
    const extension = path.extname(candidate);
    const base = path.basename(candidate, extension);
    for (let index = 1; index < 10_000; index += 1) {
      const next = path.join(directory, `${base}_${index}${extension}`);
      if (!existsSync(next)) return next;
    }
    throw new ScopeViolationError("Could not allocate a unique output filename.", "OUTPUT_EXISTS");
  }

  resolveTempPath(filename: string): string {
    if (typeof filename !== "string" || !filename.trim() || path.isAbsolute(filename)) {
      throw new ScopeViolationError("Temporary filename must be a simple relative name.", "INVALID_PATH");
    }
    const candidate = path.resolve(this.scope.sessionTempDir, filename);
    this.assertPathWithin(this.scope.sessionTempDir, candidate, "Temporary path");
    return candidate;
  }

  nextTempHandleId(): DatasetHandleId {
    let max = 0;
    for (const key of this.scope.tempLayers.keys()) {
      const match = /^T(\d+)$/.exec(key);
      if (match) max = Math.max(max, Number(match[1]));
    }
    return `T${max + 1}`;
  }

  registerTempLayer(handle: DatasetHandle): void {
    if (!/^T\d+$/.test(handle.handleId)) {
      throw new ScopeViolationError("Temporary layer handle must use the T<n> form.", "INVALID_HANDLE");
    }
    if (!handle.resolvedPath) {
      throw new ScopeViolationError("Temporary layer requires a local resolvedPath.", "INVALID_HANDLE");
    }
    this.assertPathWithin(this.scope.sessionTempDir, handle.resolvedPath, "Temporary layer path");
    this.scope.tempLayers.set(handle.handleId, handle);
  }

  authorizeConnection(connectionId: string, mode: "read_only" | "read_write", schema?: string): { mode: "read_only" | "read_write"; allowedSchemas?: string[] } {
    if (typeof connectionId !== "string" || !connectionId.trim()) {
      throw new ScopeViolationError("connectionId is required; raw connection strings are forbidden.", "CONNECTION_NOT_AUTHORIZED");
    }
    const authorization = this.scope.authorizedConnections[connectionId];
    if (!authorization) {
      throw new ScopeViolationError(
        `Connection '${connectionId}' is not authorized for this session.`,
        "CONNECTION_NOT_AUTHORIZED",
      );
    }
    if (mode === "read_write" && authorization.mode !== "read_write") {
      throw new ScopeViolationError(
        `Connection '${connectionId}' is authorized read-only; write operations are blocked.`,
        "CONNECTION_READ_ONLY",
      );
    }
    if (schema && authorization.allowedSchemas?.length && !authorization.allowedSchemas.includes(schema)) {
      throw new ScopeViolationError(
        `Schema '${schema}' is not in the authorized schema list for connection '${connectionId}'.`,
        "SCHEMA_NOT_AUTHORIZED",
      );
    }
    return authorization;
  }

  sanitizeLogText(text: string): string {
    return sanitizeGdalLogText(text)
      .replace(/\bsk-[A-Za-z0-9_-]{8,}\b/g, "[redacted]")
      .replace(/\b(api[-_]?key|token|secret)\s*[:=]\s*[^\s,;]+/gi, "$1=[redacted]")
      .replace(/([a-z][a-z0-9+.-]*:\/\/)([^:@/\s]+):([^@/\s]+)@/gi, "$1$2:[redacted]@");
  }

  redactArgs(value: unknown, depth = 0): unknown {
    if (depth > 8) return "[truncated]";
    if (typeof value === "string") return this.sanitizeLogText(value);
    if (Array.isArray(value)) return value.map((entry) => this.redactArgs(entry, depth + 1));
    if (value && typeof value === "object") {
      const output: Record<string, unknown> = {};
      for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
        output[key] = SECRET_KEY.test(key) ? "[redacted]" : this.redactArgs(entry, depth + 1);
      }
      return output;
    }
    return value;
  }
}

export function statSignature(filePath: string): string {
  try {
    const stats = statSync(filePath);
    return `${stats.mtimeMs}:${stats.size}`;
  } catch {
    return "missing";
  }
}

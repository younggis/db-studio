import { existsSync } from "node:fs";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import {
  geoPackageFidColumnName,
  geoPackageGeometryColumnName,
  type GdalOperationOptions,
  type GdalService,
  type GisFieldInfo,
  type GisLayerInfo,
} from "../index.js";

export interface WorkspaceImportOptions extends GdalOperationOptions {
  sourceLayer?: string;
  sourceEncoding?: string;
  alias?: string;
  targetCrs?: string;
}

export interface WorkspaceLayer {
  /** Layer name inside the workspace GeoPackage. */
  alias: string;
  sourcePath: string;
  sourceLayer: string;
  geometryColumn: string;
  fields: GisFieldInfo[];
  fieldNames: string[];
  layerInfo: GisLayerInfo;
  fidColumn: string;
}

/**
 * Session-scoped temporary GeoPackage workspace used to stage layers for
 * SpatiaLite SQL spatial analysis. Every imported layer gets an R-Tree spatial
 * index (GeoPackage SPATIAL_INDEX=YES) and a unique layer name.
 */
export class TempGpkgWorkspace {
  private counter = 0;
  private readonly layers = new Map<string, WorkspaceLayer>();

  private constructor(
    private readonly gdal: GdalService,
    readonly directory: string,
    readonly path: string,
  ) {}

  static async create(gdal: GdalService, options: { parentDir?: string } = {}): Promise<TempGpkgWorkspace> {
    if (options.parentDir) await mkdir(options.parentDir, { recursive: true });
    const directory = await mkdtemp(path.join(options.parentDir ?? os.tmpdir(), "dbstudio-gis-workspace-"));
    const workspace = new TempGpkgWorkspace(gdal, directory, path.join(directory, "workspace.gpkg"));
    await mkdir(directory, { recursive: true });
    return workspace;
  }

  getLayers(): WorkspaceLayer[] {
    return [...this.layers.values()];
  }

  async importLayer(sourcePath: string, options: WorkspaceImportOptions = {}): Promise<WorkspaceLayer> {
    if (options.signal?.aborted) {
      const error = new Error("Spatial analysis was cancelled.");
      error.name = "AbortError";
      throw error;
    }
    const sourceInfo = await this.gdal.inspect(sourcePath, { sourceEncoding: options.sourceEncoding });
    const layer = options.sourceLayer
      ? sourceInfo.layers.find((candidate) => candidate.name === options.sourceLayer)
      : sourceInfo.layers[0];
    if (!layer) {
      throw new Error(
        `Layer '${options.sourceLayer ?? "(default)"}' was not found in ${path.basename(sourcePath)}. ` +
        `Available layers: ${sourceInfo.layers.map((candidate) => candidate.name).join(", ") || "(none)"}.`,
      );
    }
    const alias = options.alias?.trim() || `layer_${++this.counter}`;
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(alias)) {
      throw new Error("Workspace layer alias must be a plain SQL identifier.");
    }
    if (this.layers.has(alias)) throw new Error(`Workspace layer alias '${alias}' is already in use.`);
    const args = [
      "-f", "GPKG",
      ...(existsSync(this.path) ? ["-update"] : []),
      this.path,
      sourcePath,
      ...(options.sourceLayer ? [options.sourceLayer] : []),
      "-nln", alias,
      "-lco", "SPATIAL_INDEX=YES",
      "-gt", "unlimited",
      "-progress",
    ];
    if (options.targetCrs) args.push("-t_srs", options.targetCrs);
    // Keep source attributes named like GeoPackage's reserved fid/geom columns.
    const outputFidColumn = geoPackageFidColumnName([layer]);
    const outputGeometryColumn = geoPackageGeometryColumnName([layer]);
    if (outputFidColumn) args.push("-lco", `FID=${outputFidColumn}`);
    if (outputGeometryColumn) args.push("-lco", `GEOMETRY_NAME=${outputGeometryColumn}`);
    await this.gdal.executeOgr2Ogr(args, {
      signal: options.signal,
      onProgress: options.onProgress,
    });
    const workspaceInfo = await this.gdal.inspect(this.path);
    const imported = workspaceInfo.layers.find((candidate) => candidate.name === alias);
    if (!imported) throw new Error(`Imported workspace layer '${alias}' was not readable after staging.`);
    const geometryColumn = imported.geometryFields?.[0]?.name ?? "geom";
    const fieldNames = imported.fields.map((field) => field.name);
    const fidColumn = imported.fidColumnName ?? "fid";
    const staged: WorkspaceLayer = {
      alias,
      sourcePath,
      sourceLayer: layer.name,
      geometryColumn,
      fields: imported.fields,
      fieldNames,
      layerInfo: imported,
      fidColumn,
    };
    this.layers.set(alias, staged);
    return staged;
  }

  async dispose(): Promise<void> {
    this.layers.clear();
    await rm(this.directory, { recursive: true, force: true }).catch(() => undefined);
  }
}

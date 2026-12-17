import { type GdalOperationOptions, type GdalService, type GisFieldInfo, type GisLayerInfo } from "../index.js";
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
export declare class TempGpkgWorkspace {
    private readonly gdal;
    readonly directory: string;
    readonly path: string;
    private counter;
    private readonly layers;
    private constructor();
    static create(gdal: GdalService, options?: {
        parentDir?: string;
    }): Promise<TempGpkgWorkspace>;
    getLayers(): WorkspaceLayer[];
    importLayer(sourcePath: string, options?: WorkspaceImportOptions): Promise<WorkspaceLayer>;
    dispose(): Promise<void>;
}
//# sourceMappingURL=workspace.d.ts.map
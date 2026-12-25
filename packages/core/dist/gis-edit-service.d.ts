import { type DatabaseAdapter } from "@db-studio/database";
import { GdalService, type GisDatasetInfo } from "@db-studio/gis";
import { type DatabaseEngine } from "@db-studio/shared";
import type { EditFieldDef, GisEditExportLayerInput, GisEditFeatureInput, GisEditLayerPayload, GisEditReferenceImagePayload, GisEditSaveDbNewResult, GisEditWriteBackResult } from "@db-studio/shared/ipc-contracts";
export declare function geojsonToWkb(geom: Record<string, unknown>): Buffer;
export declare function validateReadonlySpatialQuery(sql: string): string;
export declare function resolveOracleDefaultSchema(adapter: DatabaseAdapter): Promise<string>;
export declare function editLoadFile(gis: GdalService, file: string, options?: {
    sourceLayer?: string;
    sourceEncoding?: string;
    acceptGarbledText?: boolean;
    limit?: number;
}): Promise<GisEditLayerPayload>;
export declare function editLoadDbTable(adapter: DatabaseAdapter, rawEngine: DatabaseEngine, input: {
    schema?: string;
    table: string;
    geometryColumn?: string;
    limit?: number;
}): Promise<GisEditLayerPayload>;
export declare function editLoadDbQuery(adapter: DatabaseAdapter, rawEngine: DatabaseEngine, input: {
    sql: string;
    parameters?: unknown[];
    geometryColumn?: string;
    limit?: number;
}): Promise<GisEditLayerPayload>;
export declare function editExportFile(gis: GdalService, input: {
    layer: GisEditExportLayerInput;
    outputPath: string;
    targetLayerName?: string;
    sourceCrs?: string;
    targetCrs?: string;
    targetEncoding?: string;
}): Promise<{
    ok: true;
    dataset: GisDatasetInfo;
}>;
export declare function editSaveDbNew(adapter: DatabaseAdapter, rawEngine: DatabaseEngine, sqliteDatabasePath: string | undefined, input: {
    schema?: string;
    table: string;
    geometryColumn?: string;
    srid?: number;
    createSpatialIndex?: boolean;
    overwrite?: boolean;
    layer: GisEditExportLayerInput;
}): Promise<GisEditSaveDbNewResult>;
export declare function editWriteDbBack(adapter: DatabaseAdapter, rawEngine: DatabaseEngine, sqliteDatabasePath: string | undefined, input: {
    schema: string;
    table: string;
    geometryColumn: string;
    srid: number;
    spatialType?: "geometry" | "geography";
    primaryKeys: string[];
    fields: EditFieldDef[];
    inserts: GisEditFeatureInput[];
    updates: GisEditFeatureInput[];
    deletes: Array<{
        primaryKeyValues: Record<string, unknown>;
    }>;
}): Promise<GisEditWriteBackResult>;
export declare function editLoadReferenceImage(gis: GdalService, filePath: string, options?: {
    maxDimension?: number;
}): Promise<GisEditReferenceImagePayload>;
//# sourceMappingURL=gis-edit-service.d.ts.map
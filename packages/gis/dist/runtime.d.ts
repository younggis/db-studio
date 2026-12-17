/** Adds sibling GDAL/PROJ data paths without changing the caller's environment. */
export declare function resolveGdalRuntimeEnvironment(source: NodeJS.ProcessEnv): NodeJS.ProcessEnv;
export interface GdalSpatialCapabilities {
    sqliteVersion: string | null;
    spatialiteVersion: string | null;
    geosVersion: string | null;
    sqliteAvailable: boolean;
    spatialiteAvailable: boolean;
    geosAvailable: boolean;
    /** "full" enables SpatiaLite/GEOS analysis operators; "limited" keeps ETL/reproject only. */
    spatialAnalysisMode: "full" | "limited";
    probedAt: string;
}
/** Probes the bundled OGR SQLite dialect for SQLite, SpatiaLite and GEOS support. */
export declare function probeGdalSpatialCapabilities(source?: NodeJS.ProcessEnv): GdalSpatialCapabilities;
export declare function clearGdalCapabilityCache(): void;
//# sourceMappingURL=runtime.d.ts.map
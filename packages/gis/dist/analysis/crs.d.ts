export type CrsUnit = "degree" | "meter" | "unknown";
/**
 * Compacts verbose WKT CRS definitions to a stable EPSG/auth label when the
 * definition exposes a root authority or is the standard unnamed WGS 84 WKT
 * emitted by MapInfo TAB files. Other WKT definitions are returned unchanged.
 */
export declare function compactCrsDefinition(crs: string | null | undefined): string | null;
/** Normalizes common CRS labels such as "EPSG:4326", WKT authorities, or URNs. */
export declare function normalizeCrsCode(crs: string | null | undefined): string | null;
export declare function crsEpsgCode(crs: string | null | undefined): string | null;
export declare function crsUnitOf(crs: string | null | undefined): CrsUnit;
export declare function crsCodesEqual(a: string | null | undefined, b: string | null | undefined): boolean;
export interface ProjectedCrsRecommendation {
    /** Recommended EPSG code in the form EPSG:xxxx. */
    epsg: string;
    kind: "cgcs2000" | "utm" | "existing" | "fallback";
    zone?: number;
    centralMeridian?: number;
    reason: string;
}
/**
 * Deterministically recommends a metric projected CRS for a layer extent.
 * China mainland extents use CGCS2000 3-degree Gauss-Kruger (EPSG:4513-4533);
 * other extents use the WGS 84 / UTM zone containing the extent centre.
 */
export declare function recommendProjectedCrs(bbox: readonly [number, number, number, number] | {
    minX: number;
    minY: number;
    maxX: number;
    maxY: number;
} | null | undefined, sourceCrs?: string | null): ProjectedCrsRecommendation;
export declare function guessCrsUnitFromCrs(crs: string | null | undefined): CrsUnit;
//# sourceMappingURL=crs.d.ts.map
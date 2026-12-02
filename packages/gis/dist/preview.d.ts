export interface GisPreviewLayerShape {
    geometryType?: string | null;
    baseGeometryType?: string | null;
    geometryFields?: Array<{
        type: string | null;
    }>;
    extent?: {
        minX: number;
        minY: number;
        maxX: number;
        maxY: number;
    } | null;
}
/** Preview ceilings balance coverage with interactive map rendering cost. */
export declare function gisPreviewFeatureLimit(layer: GisPreviewLayerShape | null | undefined): number;
/** Simplification tolerance that stays below roughly half a screen pixel at the map overview scale. */
export declare function gisPreviewSimplifyTolerance(layer: GisPreviewLayerShape | null | undefined): number | undefined;
//# sourceMappingURL=preview.d.ts.map
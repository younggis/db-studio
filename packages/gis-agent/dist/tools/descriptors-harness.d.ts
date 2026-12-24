import type { GisToolDescriptor } from "./contracts.js";
import { type GeometryMetrics } from "../micro-op.js";
export declare function computeGeoJsonMetrics(geom: unknown): GeometryMetrics;
/**
 * Spatial Harness Tier 2 (Spatial SQL), Tier 3 (Sandboxed Micro-Op), and
 * #6 Cartography / High-Res Map Export controlled tool descriptors.
 */
export declare function appendSpatialHarnessTools(tools: GisToolDescriptor[]): void;
//# sourceMappingURL=descriptors-harness.d.ts.map
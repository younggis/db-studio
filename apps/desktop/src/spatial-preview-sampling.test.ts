import { describe, expect, it } from "vitest";
import {
  classifySpatialGeometryType,
  sampleSpatialPreviewRowIndices,
  spatialPreviewFeatureLimit,
  spatialPreviewVerticesPerFeature,
} from "./spatial-preview-sampling";

describe("spatial preview sampling", () => {
  it("uses larger row budgets for points and smaller budgets for polygon geometry", () => {
    expect(classifySpatialGeometryType("Point")).toBe("point");
    expect(classifySpatialGeometryType("MultiPolygon")).toBe("polygon");
    expect(spatialPreviewFeatureLimit("point")).toBe(100_000);
    expect(spatialPreviewFeatureLimit("multipoint")).toBe(50_000);
    expect(spatialPreviewFeatureLimit("line")).toBe(40_000);
    expect(spatialPreviewFeatureLimit("polygon")).toBe(10_000);
  });

  it("samples evenly across the full result set instead of taking only its first rows", () => {
    const indices = sampleSpatialPreviewRowIndices(10_000_000, 100_000);
    expect(indices).toHaveLength(100_000);
    expect(indices[0]).toBe(0);
    expect(indices.at(-1)).toBe(9_999_999);
    expect(indices[50_000]).toBeGreaterThan(4_999_000);
    expect(indices[50_000]).toBeLessThan(5_001_000);
  });

  it("keeps the aggregate SQL geometry work within its vertex budget", () => {
    expect(spatialPreviewVerticesPerFeature(100_000)).toBe(2);
    expect(spatialPreviewVerticesPerFeature(10_000)).toBe(20);
    expect(spatialPreviewVerticesPerFeature(1_000)).toBe(200);
    expect(spatialPreviewVerticesPerFeature(1)).toBe(16_000);
  });
});

import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  SnapIndex,
  addEditFeature,
  adjustEditEdge,
  canWriteBackSession,
  createLoadedEditSession,
  createNewEditSession,
  deleteEditFeature,
  deleteEditVertex,
  getEditDiffSummary,
  insertEditVertex,
  mapToPixel,
  moveEditFeature,
  moveEditVertex,
  pixelToMap,
  redoEditSession,
  serializeEditedLayerToGeoJson,
  serializeEmptyPrototypeGeoJson,
  solveGeoreference,
  undoEditSession,
  updateEditAttributes,
  validateEditGeometry,
  validateFieldSchema,
  type EditFieldDef,
  type GeoJsonGeometry,
  type GroundControlPoint,
} from "./edit-kernel.js";
import {
  applyGeorefPointWithNativeFallback,
  snapPointWithNativeFallback,
  solveGeorefWithNativeFallback,
  validateEditGeometryWithNativeFallback,
} from "./edit-kernel-native.js";
import { loadGisNativeAddon } from "./native.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "..", "..", "..");
const fixtureDir = path.join(repoRoot, "tests", "fixtures", "gis-edit");

async function loadJson<T>(file: string): Promise<T> {
  const raw = await readFile(path.join(fixtureDir, file), "utf8");
  return JSON.parse(raw) as T;
}

interface GeoJsonFc {
  type: "FeatureCollection";
  name: string;
  features: Array<{
    type: "Feature";
    properties: Record<string, unknown>;
    geometry: GeoJsonGeometry;
  }>;
}

interface GeorefFixture {
  imageWidth: number;
  imageHeight: number;
  exactAffine: {
    gcps: GroundControlPoint[];
    expectedImageCorners: {
      topLeft: [number, number];
      topRight: [number, number];
      bottomRight: [number, number];
      bottomLeft: [number, number];
    };
    expectedTestPoints: Array<{
      label: string;
      pixelX: number;
      pixelY: number;
      expectedMapX: number;
      expectedMapY: number;
    }>;
    tolerance: number;
    expectedMaxRms: number;
  };
  rotatedAffine: {
    gcps: GroundControlPoint[];
    expectedTestPoints: Array<{
      label: string;
      pixelX: number;
      pixelY: number;
      expectedMapX: number;
      expectedMapY: number;
    }>;
    tolerance: number;
    expectedMaxRms: number;
  };
  perturbedAffine: {
    gcps: GroundControlPoint[];
    expectedTestPoints: Array<{
      label: string;
      pixelX: number;
      pixelY: number;
      expectedMapX: number;
      expectedMapY: number;
    }>;
    tolerance: number;
    expectedMaxRms: number;
  };
  collinearGcps: GroundControlPoint[];
}

const SAMPLE_FIELDS: EditFieldDef[] = [
  { name: "name", dataType: "String", nullable: false, defaultValue: "未命名", width: 64 },
  { name: "level", dataType: "Integer", nullable: false, defaultValue: 1 },
  { name: "score", dataType: "Real", nullable: true, defaultValue: 2.5 },
  { name: "active", dataType: "Boolean", nullable: false, defaultValue: true },
];

describe("@db-studio/gis edit-kernel & native parity (AC-1, AC-3, AC-4, AC-5)", () => {
  it("AC-1: validates custom field schemas and serializes new Point/LineString/Polygon & 0-feature layers", () => {
    expect(() => validateFieldSchema([
      { name: "geom", dataType: "String", nullable: true },
    ])).toThrow(/geom/i);
    expect(() => validateFieldSchema([
      { name: "Name", dataType: "String", nullable: true },
      { name: "name", dataType: "Integer", nullable: true },
    ])).toThrow(/重复/);

    const session = createNewEditSession("test_polys", "Polygon", "EPSG:4326", SAMPLE_FIELDS);
    expect(canWriteBackSession(session).allowed).toBe(false);

    // 0-feature prototype preserves schema & CRS
    const proto = JSON.parse(serializeEmptyPrototypeGeoJson(session)) as GeoJsonFc;
    expect(proto.features).toHaveLength(1);
    expect(proto.features[0]?.geometry.type).toBe("Polygon");
    expect(Object.keys(proto.features[0]?.properties ?? {})).toEqual(["name", "level", "score", "active"]);

    addEditFeature(
      session,
      {
        type: "Polygon",
        coordinates: [[[116.31, 39.91], [116.35, 39.91], [116.35, 39.94], [116.31, 39.94], [116.31, 39.91]]],
      },
      { name: "地块1", level: 3, score: 88.5, active: false },
    );
    addEditFeature(
      session,
      {
        type: "Polygon",
        coordinates: [[[116.36, 39.91], [116.39, 39.91], [116.39, 39.93], [116.36, 39.91]]],
      },
    );

    const exported = JSON.parse(serializeEditedLayerToGeoJson(session)) as GeoJsonFc;
    expect(exported.features).toHaveLength(2);
    expect(exported.features[0]?.properties).toEqual({
      name: "地块1",
      level: 3,
      score: 88.5,
      active: false,
    });
    expect(exported.features[1]?.properties).toEqual({
      name: "未命名",
      level: 1,
      score: 2.5,
      active: true,
    });
  });

  it("AC-3: solves georef_gcps.json in both pure TS and native addon within tolerances", async () => {
    const fixture = await loadJson<GeorefFixture>("georef_gcps.json");
    const cliEnv = { ...process.env, DBSTUDIO_GIS_ENGINE: "cli" };
    const nativeAddon = loadGisNativeAddon(process.env);
    const envs: Array<{ label: string; env: NodeJS.ProcessEnv }> = [
      { label: "ts-cli", env: cliEnv },
      ...(nativeAddon ? [{ label: "rust-native", env: { ...process.env, DBSTUDIO_GIS_ENGINE: "rust" } }] : []),
    ];

    for (const mode of envs) {
      const exactSol = solveGeorefWithNativeFallback(
        fixture.exactAffine.gcps,
        "affine",
        fixture.imageWidth,
        fixture.imageHeight,
        mode.env,
      );
      expect(exactSol.rmsError).toBeLessThanOrEqual(fixture.exactAffine.expectedMaxRms);
      expect(exactSol.corners?.topLeft[0]).toBeCloseTo(fixture.exactAffine.expectedImageCorners.topLeft[0], 6);
      expect(exactSol.corners?.topLeft[1]).toBeCloseTo(fixture.exactAffine.expectedImageCorners.topLeft[1], 6);
      expect(exactSol.corners?.bottomRight[0]).toBeCloseTo(fixture.exactAffine.expectedImageCorners.bottomRight[0], 6);
      expect(exactSol.corners?.bottomRight[1]).toBeCloseTo(fixture.exactAffine.expectedImageCorners.bottomRight[1], 6);

      for (const pt of fixture.exactAffine.expectedTestPoints) {
        const mapped = applyGeorefPointWithNativeFallback(exactSol, "pixelToMap", pt.pixelX, pt.pixelY, mode.env);
        expect(Math.abs(mapped[0] - pt.expectedMapX)).toBeLessThanOrEqual(fixture.exactAffine.tolerance);
        expect(Math.abs(mapped[1] - pt.expectedMapY)).toBeLessThanOrEqual(fixture.exactAffine.tolerance);
        const back = applyGeorefPointWithNativeFallback(exactSol, "mapToPixel", mapped[0], mapped[1], mode.env);
        expect(Math.abs(back[0] - pt.pixelX)).toBeLessThan(1e-6);
        expect(Math.abs(back[1] - pt.pixelY)).toBeLessThan(1e-6);
      }

      const rotSol = solveGeorefWithNativeFallback(
        fixture.rotatedAffine.gcps,
        "affine",
        fixture.imageWidth,
        fixture.imageHeight,
        mode.env,
      );
      expect(rotSol.rmsError).toBeLessThanOrEqual(fixture.rotatedAffine.expectedMaxRms);
      for (const pt of fixture.rotatedAffine.expectedTestPoints) {
        const mapped = pixelToMap(rotSol, pt.pixelX, pt.pixelY);
        expect(Math.abs(mapped[0] - pt.expectedMapX)).toBeLessThanOrEqual(fixture.rotatedAffine.tolerance);
        expect(Math.abs(mapped[1] - pt.expectedMapY)).toBeLessThanOrEqual(fixture.rotatedAffine.tolerance);
      }

      const pertSol = solveGeorefWithNativeFallback(
        fixture.perturbedAffine.gcps,
        "affine",
        undefined,
        undefined,
        mode.env,
      );
      expect(pertSol.rmsError).toBeLessThanOrEqual(fixture.perturbedAffine.expectedMaxRms);
      for (const pt of fixture.perturbedAffine.expectedTestPoints) {
        const mapped = mapToPixel(pertSol, pt.expectedMapX, pt.expectedMapY);
        expect(Math.abs(mapped[0] - pt.pixelX)).toBeLessThanOrEqual(0.5);
        expect(Math.abs(mapped[1] - pt.pixelY)).toBeLessThanOrEqual(0.5);
      }

      expect(() => solveGeorefWithNativeFallback(
        fixture.collinearGcps,
        "affine",
        undefined,
        undefined,
        mode.env,
      )).toThrow(/共线/);
    }

    // Pure TS solveGeoreference Polynomial2 check
    const polyGcps: GroundControlPoint[] = [
      [0, 0], [100, 0], [200, 0], [0, 100], [100, 50], [200, 100], [60, 80],
    ].map(([u, v], idx) => ({
      id: `q${idx}`,
      pixelX: u!,
      pixelY: v!,
      mapX: 116.3 + 0.0005 * u! + 1e-7 * u! * u!,
      mapY: 39.95 - 0.0005 * v! + 1e-7 * u! * v!,
      enabled: true,
    }));
    const polySol = solveGeoreference(polyGcps, "polynomial2");
    expect(polySol.rmsError).toBeLessThan(1e-9);
    const mapped = pixelToMap(polySol, 120, 40);
    const back = mapToPixel(polySol, mapped[0], mapped[1]);
    expect(Math.abs(back[0] - 120)).toBeLessThan(1e-6);
    expect(Math.abs(back[1] - 40)).toBeLessThan(1e-6);
  });

  it("AC-4: loads fixture GeoJSONs and exercises add/move/delete/vertex/edge/attributes/undo/redo/validity", async () => {
    const polyFc = await loadJson<GeoJsonFc>("edit_polygons.geojson");
    const session = createLoadedEditSession(
      "edit_polygons",
      "Polygon",
      "EPSG:4326",
      [
        { name: "id", dataType: "Integer", nullable: false, defaultValue: 99 },
        { name: "name", dataType: "String", nullable: false, defaultValue: "新地块" },
        { name: "parcel_no", dataType: "Integer", nullable: true },
        { name: "area_ha", dataType: "Real", nullable: true },
        { name: "approved", dataType: "Boolean", nullable: true, defaultValue: false },
      ],
      { kind: "vectorFile", path: path.join(fixtureDir, "edit_polygons.geojson"), layerName: "edit_polygons", driver: "GeoJSON" },
      polyFc.features.map((f, idx) => ({
        clientId: `p_${idx}`,
        fid: idx + 1,
        primaryKeyValues: null,
        geometry: f.geometry,
        properties: f.properties,
        state: "unchanged",
      })),
    );

    moveEditFeature(session, 0, 0.001, 0.001);
    moveEditVertex(session, 0, 0, 0, [116.314, 39.914]);
    let ring = (session.features[0]?.geometry as Extract<GeoJsonGeometry, { type: "Polygon" }>).coordinates[0]!;
    expect(ring[0]).toEqual([116.314, 39.914]);
    expect(ring[4]).toEqual([116.314, 39.914]);

    insertEditVertex(session, 0, 0, 1, [116.348, 39.925]);
    adjustEditEdge(session, 0, 0, 0, 0, -0.001);
    deleteEditVertex(session, 0, 0, 2);
    updateEditAttributes(session, 0, { name: "地块甲_TS更新", approved: false });

    addEditFeature(session, {
      type: "Polygon",
      coordinates: [[[116.301, 39.901], [116.309, 39.901], [116.309, 39.909], [116.301, 39.901]]],
    });
    deleteEditFeature(session, 1);

    const diff = getEditDiffSummary(session);
    expect(diff).toEqual({ insertedCount: 1, updatedCount: 1, deletedCount: 1, totalChanges: 3 });

    expect(undoEditSession(session)).toBe(true);
    expect(session.deletedFeatures).toHaveLength(0);
    expect(redoEditSession(session)).toBe(true);
    expect(session.deletedFeatures).toHaveLength(1);

    for (const feat of session.features) {
      expect(validateEditGeometry(feat.geometry, "Polygon").valid).toBe(true);
    }

    const bowtie: GeoJsonGeometry = {
      type: "Polygon",
      coordinates: [[[116.31, 39.91], [116.33, 39.93], [116.33, 39.91], [116.31, 39.93], [116.31, 39.91]]],
    };
    expect(validateEditGeometry(bowtie, "Polygon").valid).toBe(false);
    expect(validateEditGeometryWithNativeFallback(
      { geometry: bowtie, expectedType: "Polygon", useGeos: false },
      { ...process.env, DBSTUDIO_GIS_ENGINE: "cli" },
    ).valid).toBe(false);
  });

  it("AC-5: verifies ArcMap Endpoint > Vertex > Edge snapping priority & tolerance on fixtures (TS + native)", async () => {
    const pts = (await loadJson<GeoJsonFc>("edit_points.geojson")).features.map((f) => f.geometry);
    const lines = (await loadJson<GeoJsonFc>("edit_lines.geojson")).features.map((f) => f.geometry);
    const polys = (await loadJson<GeoJsonFc>("edit_polygons.geojson")).features.map((f) => f.geometry);
    const allGeoms = [...pts, ...lines, ...polys];

    const scale = 10_000; // 12 px = 0.0012 deg
    const config = { enabled: true, endpoint: true, vertex: true, edge: true, tolerancePx: 12 };
    const tsIndex = SnapIndex.fromGeometries(allGeoms);

    const nativeAddon = loadGisNativeAddon(process.env);
    const envs: NodeJS.ProcessEnv[] = [
      { ...process.env, DBSTUDIO_GIS_ENGINE: "cli" },
      ...(nativeAddon ? [{ ...process.env, DBSTUDIO_GIS_ENGINE: "rust" }] : []),
    ];

    for (const env of envs) {
      // Endpoint priority on line[0] start [116.310, 39.940]
      const ep = snapPointWithNativeFallback({ cursor: [116.3104, 39.9403], scale, config, geometries: allGeoms }, env);
      expect(ep.snapped).toBe(true);
      expect(ep.kind).toBe("endpoint");
      expect(ep.point[0]).toBeCloseTo(116.31, 9);
      expect(ep.point[1]).toBeCloseTo(39.94, 9);

      // Vertex priority on line[0] interior vertex [116.350, 39.940]
      const vx = snapPointWithNativeFallback({ cursor: [116.3503, 39.9396], scale, config, geometries: allGeoms }, env);
      expect(vx.snapped).toBe(true);
      expect(vx.kind).toBe("vertex");
      expect(vx.point[0]).toBeCloseTo(116.35, 9);
      expect(vx.point[1]).toBeCloseTo(39.94, 9);

      // Edge snap onto horizontal line[0] segment ([116.310, 39.940] -> [116.350, 39.940])
      const edge = snapPointWithNativeFallback({ cursor: [116.33, 39.9405], scale, config, geometries: allGeoms }, env);
      expect(edge.snapped).toBe(true);
      expect(edge.kind).toBe("edge");
      expect(edge.point[0]).toBeCloseTo(116.33, 9);
      expect(edge.point[1]).toBeCloseTo(39.94, 9);

      // Outside tolerance (> 0.0012 deg) -> no snap
      const miss = snapPointWithNativeFallback({ cursor: [116.33, 39.943], scale, config, geometries: allGeoms }, env);
      expect(miss.snapped).toBe(false);
      expect(miss.kind).toBeNull();
      expect(miss.point).toEqual([116.33, 39.943]);
    }

    // Multi-layer SnapIndex & self-snap exclusion
    const layered = SnapIndex.fromLayeredGeometries([
      { layerIndex: 0, geometries: pts },
      { layerIndex: 1, geometries: lines },
      { layerIndex: 2, geometries: polys },
    ]);
    const hit = layered.snap([116.3152, 39.9152], scale, config);
    expect(hit.snapped).toBe(true);
    expect(hit.kind).toBe("vertex");
    expect(hit.layerIndex).toBe(2);

    const excluded = layered.snap([116.3152, 39.9152], scale, config, {
      layerIndex: 2,
      featureIndex: 0,
      partIndex: 0,
      vertexIndex: 0,
    });
    expect(excluded.snapped).toBe(false);
    expect(tsIndex.isEmpty).toBe(false);
  });
});

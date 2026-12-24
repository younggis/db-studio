import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  DEFAULT_WGS84_EXTENT,
  addFeatureState,
  addGcpState,
  adjustEdgeState,
  applyWriteBackResultState,
  assignMapPointToPickingGcpState,
  buildExportLayerInput,
  buildWriteBackInput,
  canWriteBackSession,
  createLoadedLayerEditorState,
  createNewLayerEditorState,
  deleteFeatureState,
  deleteGcpState,
  deleteVertexState,
  fitExtentToGeorefState,
  insertVertexState,
  moveFeatureState,
  moveVertexState,
  panEditorExtent,
  redoState,
  repairFeatureGeometry,
  setReferenceImageState,
  setSnapConfigState,
  setToolModeState,
  snapCursorInState,
  switchLayerCrsState,
  undoState,
  updateAttributesState,
  updateFieldSchemaState,
  updateGcpState,
  validateEditGeometry,
  zoomEditorExtent,
  type GeoJsonGeometry,
  type GroundControlPoint,
} from "./gis-edit-state";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "..", "..", "..");
const fixtureDir = path.join(repoRoot, "tests", "fixtures", "gis-edit");

async function loadFixtureJson<T>(name: string): Promise<T> {
  const raw = await readFile(path.join(fixtureDir, name), "utf8");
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
    tolerance: number;
    expectedMaxRms: number;
  };
  collinearGcps: GroundControlPoint[];
}

describe("apps/desktop gis-edit-state acceptance suite", () => {
  it("initializes valid non-collapsed viewports for empty layers across 4326 / 3857 / projected CRS", () => {
    const s4326 = createNewLayerEditorState({
      layerName: "empty_pts",
      geometryType: "Point",
      crs: "EPSG:4326",
      fields: [
        { name: "name", dataType: "String", nullable: false, defaultValue: "默认" },
        { name: "count", dataType: "Integer", nullable: false, defaultValue: 0 },
      ],
    });
    expect(s4326.viewExtent).toEqual(DEFAULT_WGS84_EXTENT);
    expect(s4326.toolMode).toBe("draw");
    expect(canWriteBackSession(s4326.session).allowed).toBe(false);

    const zoomed = zoomEditorExtent(s4326.viewExtent, 0.5);
    expect(zoomed.maxX - zoomed.minX).toBeCloseTo((DEFAULT_WGS84_EXTENT.maxX - DEFAULT_WGS84_EXTENT.minX) * 0.5, 9);
    const panned = panEditorExtent(s4326.viewExtent, 100, -50, 1000);
    expect(panned.minX).toBeCloseTo(DEFAULT_WGS84_EXTENT.minX - 0.1, 9);
    expect(panned.minY).toBeCloseTo(DEFAULT_WGS84_EXTENT.minY - 0.05, 9);

    const s3857 = switchLayerCrsState(s4326, "EPSG:3857");
    expect(s3857.srid).toBe(3857);
    expect(s3857.viewExtent.minX).toBeGreaterThan(12_000_000);
    expect(s3857.viewExtent.maxX).toBeGreaterThan(s3857.viewExtent.minX);

    const sUtm = switchLayerCrsState(s4326, "EPSG:32650");
    expect(sUtm.srid).toBe(32650);
    expect(sUtm.viewExtent).toEqual({ minX: 0, minY: 0, maxX: 100, maxY: 100 });
  });

  it("supports new layer creation, custom fields, schema updates, and export payload building", () => {
    let state = createNewLayerEditorState({
      layerName: "roads",
      geometryType: "LineString",
      crs: "EPSG:4326",
      fields: [
        { name: "name", dataType: "String", nullable: false, defaultValue: "新建道路" },
        { name: "lanes", dataType: "Integer", nullable: false, defaultValue: 2 },
        { name: "paved", dataType: "Boolean", nullable: false, defaultValue: true },
      ],
    });

    state = addFeatureState(
      state,
      { type: "LineString", coordinates: [[116.31, 39.94], [116.35, 39.94]] },
      { name: "长安街段", lanes: 6, paved: true },
    );
    expect(state.session.features).toHaveLength(1);
    expect(state.selectedFeatureIndex).toBe(0);

    state = updateFieldSchemaState(state, [
      ...state.session.fields,
      { name: "speed_kmh", dataType: "Real", nullable: false, defaultValue: 60.5 },
    ]);
    expect(state.session.features[0]?.properties.speed_kmh).toBe(60.5);

    const exportPayload = buildExportLayerInput(state.session);
    expect(exportPayload.name).toBe("roads");
    expect(exportPayload.geometryType).toBe("LineString");
    expect(exportPayload.fields.map((f) => f.dataType)).toEqual(["string", "integer", "boolean", "real"]);
    expect(exportPayload.features).toHaveLength(1);
  });

  it("solves georeferencing from fixture GCPs, auto-fits viewport on 3rd GCP, and rejects collinear GCPs", async () => {
    const gcpsFixture = await loadFixtureJson<GeorefFixture>("georef_gcps.json");
    const pngBuf = await readFile(path.join(fixtureDir, "georef_grid_200x100.png"));

    let state = createNewLayerEditorState({
      layerName: "digitize_polys",
      geometryType: "Polygon",
      crs: "EPSG:4326",
    });

    state = setReferenceImageState(state, {
      path: path.join(fixtureDir, "georef_grid_200x100.png"),
      width: gcpsFixture.imageWidth,
      height: gcpsFixture.imageHeight,
      dataUrl: `data:image/png;base64,${pngBuf.toString("base64")}`,
      format: "png",
    });

    // Add first 2 GCPs -> not solved yet
    const g1 = addGcpState(state, {
      pixelX: gcpsFixture.exactAffine.gcps[0]!.pixelX,
      pixelY: gcpsFixture.exactAffine.gcps[0]!.pixelY,
      mapX: gcpsFixture.exactAffine.gcps[0]!.mapX,
      mapY: gcpsFixture.exactAffine.gcps[0]!.mapY,
    });
    state = g1.state;
    expect(state.georef.solution).toBeNull();

    const g2 = addGcpState(state, {
      pixelX: gcpsFixture.exactAffine.gcps[1]!.pixelX,
      pixelY: gcpsFixture.exactAffine.gcps[1]!.pixelY,
      mapX: gcpsFixture.exactAffine.gcps[1]!.mapX,
      mapY: gcpsFixture.exactAffine.gcps[1]!.mapY,
    });
    state = g2.state;
    expect(state.georef.solution).toBeNull();

    // Pick 3rd GCP interactively via map click -> solves and auto-fits viewExtent
    const g3 = addGcpState(state, {
      pixelX: gcpsFixture.exactAffine.gcps[2]!.pixelX,
      pixelY: gcpsFixture.exactAffine.gcps[2]!.pixelY,
    });
    state = setToolModeState(g3.state, "pick_gcp");
    state = { ...state, georef: { ...state.georef, pickingGcpId: g3.gcpId } };
    state = assignMapPointToPickingGcpState(
      state,
      gcpsFixture.exactAffine.gcps[2]!.mapX,
      gcpsFixture.exactAffine.gcps[2]!.mapY,
    );
    expect(state.georef.solution).not.toBeNull();
    expect(state.georef.hasAutoFitted).toBe(true);
    expect(state.georef.pickingGcpId).toBeNull();
    expect(state.georef.solution!.rmsError).toBeLessThanOrEqual(gcpsFixture.exactAffine.expectedMaxRms);

    // Add 4th GCP and verify corners
    const g4 = addGcpState(state, gcpsFixture.exactAffine.gcps[3]!);
    state = fitExtentToGeorefState(g4.state);
    const corners = state.georef.solution!.corners!;
    expect(corners.topLeft[0]).toBeCloseTo(gcpsFixture.exactAffine.expectedImageCorners.topLeft[0], 6);
    expect(corners.bottomRight[1]).toBeCloseTo(gcpsFixture.exactAffine.expectedImageCorners.bottomRight[1], 6);
    expect(state.viewExtent.minX).toBeLessThan(corners.topLeft[0]);
    expect(state.viewExtent.maxX).toBeGreaterThan(corners.bottomRight[0]);

    // Collinear GCPs produce explicit error
    let colState = createNewLayerEditorState({ layerName: "col", geometryType: "Point", crs: "EPSG:4326" });
    for (const c of gcpsFixture.collinearGcps) {
      colState = addGcpState(colState, c).state;
    }
    expect(colState.georef.solution).toBeNull();
    expect(colState.georef.error).toMatch(/共线/);

    // Deleting a GCP drops below 3 -> clears solution cleanly
    state = deleteGcpState(state, g4.gcpId);
    state = updateGcpState(state, g3.gcpId, { enabled: false });
    expect(state.georef.solution).toBeNull();
  });

  it("handles move/vertex/edge/attribute edits, undo/redo, geometry repair, and snapping on fixtures", async () => {
    const polyFc = await loadFixtureJson<GeoJsonFc>("edit_polygons.geojson");
    const lineFc = await loadFixtureJson<GeoJsonFc>("edit_lines.geojson");

    let state = createLoadedLayerEditorState({
      sourceKind: "vector_file",
      name: "edit_polygons",
      geometryType: "Polygon",
      crs: "EPSG:4326",
      srid: 4326,
      fields: [
        { name: "id", dataType: "integer", nullable: false },
        { name: "name", dataType: "string", nullable: false },
        { name: "parcel_no", dataType: "integer", nullable: true },
        { name: "area_ha", dataType: "real", nullable: true },
        { name: "approved", dataType: "boolean", nullable: true },
      ],
      features: polyFc.features.map((f, idx) => ({
        clientId: `poly_${idx}`,
        fid: idx + 1,
        primaryKeyValues: null,
        geometry: f.geometry as Record<string, unknown>,
        properties: f.properties,
      })),
      primaryKeys: [],
      truncated: false,
      omittedRows: 0,
      warnings: [],
    });

    // Snapping checks on loaded polygons (vertex snap & out-of-tolerance miss)
    state = setSnapConfigState(state, { enabled: true, endpoint: true, vertex: true, edge: true, tolerancePx: 12 });
    const snapVertex = snapCursorInState(state, [116.3152, 39.9152], 10_000);
    expect(snapVertex.snapped).toBe(true);
    expect(snapVertex.kind).toBe("vertex");
    expect(snapVertex.point).toEqual([116.315, 39.915]);

    const snapEdge = snapCursorInState(state, [116.33, 39.9154], 10_000);
    expect(snapEdge.snapped).toBe(true);
    expect(snapEdge.kind).toBe("edge");
    expect(snapEdge.point[0]).toBeCloseTo(116.33, 9);
    expect(snapEdge.point[1]).toBeCloseTo(39.915, 9);

    const snapMiss = snapCursorInState(state, [116.33, 39.918], 10_000);
    expect(snapMiss.snapped).toBe(false);

    // Move, vertex edit, edge adjust, attribute edit, add, delete, undo/redo
    state = moveFeatureState(state, 0, 0.001, 0.001);
    state = moveVertexState(state, 0, 0, 0, [116.314, 39.914]);
    state = insertVertexState(state, 0, 0, 1, [116.348, 39.925]);
    state = adjustEdgeState(state, 0, 0, 0, 0, -0.001);
    state = deleteVertexState(state, 0, 0, 2);
    state = updateAttributesState(state, 0, { name: "地块甲_Desktop", approved: false });
    state = addFeatureState(state, {
      type: "Polygon",
      coordinates: [[[116.301, 39.901], [116.309, 39.901], [116.309, 39.909], [116.301, 39.901]]],
    });
    state = deleteFeatureState(state, 1);
    expect(state.session.deletedFeatures).toHaveLength(1);
    state = undoState(state);
    expect(state.session.deletedFeatures).toHaveLength(0);
    state = redoState(state);
    expect(state.session.deletedFeatures).toHaveLength(1);

    // Geometry repair (bowtie self-intersecting polygon -> valid simple polygon)
    const bowtie: GeoJsonGeometry = {
      type: "Polygon",
      coordinates: [[[116.31, 39.91], [116.33, 39.93], [116.33, 39.91], [116.31, 39.93], [116.31, 39.91]]],
    };
    expect(validateEditGeometry(bowtie, "Polygon").valid).toBe(false);
    const repaired = repairFeatureGeometry(bowtie, "Polygon");
    expect(validateEditGeometry(repaired, "Polygon").valid).toBe(true);

    // Endpoint > Vertex > Edge priority on edit_lines
    const lineState = createLoadedLayerEditorState({
      sourceKind: "vector_file",
      name: "edit_lines",
      geometryType: "LineString",
      crs: "EPSG:4326",
      srid: 4326,
      fields: [{ name: "name", dataType: "string", nullable: false }],
      features: lineFc.features.map((f, idx) => ({
        clientId: `l_${idx}`,
        geometry: f.geometry as Record<string, unknown>,
        properties: f.properties,
      })),
      primaryKeys: [],
      truncated: false,
      omittedRows: 0,
      warnings: [],
    });
    const epSnap = snapCursorInState(lineState, [116.3103, 39.9402], 10_000);
    expect(epSnap.snapped).toBe(true);
    expect(epSnap.kind).toBe("endpoint");
  });

  it("enforces write-back gating and builds/applies database write-back diffs", () => {
    const queryState = createLoadedLayerEditorState({
      sourceKind: "database_query",
      name: "query_pts",
      geometryType: "Point",
      crs: "EPSG:4326",
      srid: 4326,
      sql: "SELECT * FROM edit_points",
      geometryColumn: "geom",
      fields: [{ name: "name", dataType: "string", nullable: false }],
      features: [],
      primaryKeys: [],
      truncated: false,
      omittedRows: 0,
      warnings: [],
    }, { connectionId: "conn_1" });
    expect(canWriteBackSession(queryState.session).allowed).toBe(false);
    expect(() => buildWriteBackInput(queryState)).toThrow();

    const noPkTable = createLoadedLayerEditorState({
      sourceKind: "database_table",
      name: "no_pk",
      schema: "main",
      table: "no_pk",
      geometryType: "Point",
      crs: "EPSG:4326",
      srid: 4326,
      geometryColumn: "geom",
      fields: [{ name: "name", dataType: "string", nullable: false }],
      features: [],
      primaryKeys: [],
      truncated: false,
      omittedRows: 0,
      warnings: [],
    }, { connectionId: "conn_1" });
    expect(canWriteBackSession(noPkTable.session).allowed).toBe(false);

    let dbState = createLoadedLayerEditorState({
      sourceKind: "database_table",
      name: "edit_points",
      schema: "main",
      table: "edit_points",
      geometryType: "Point",
      crs: "EPSG:4326",
      srid: 4326,
      geometryColumn: "geom",
      fields: [
        { name: "id", dataType: "integer", nullable: false, primaryKey: true, autoGenerated: true },
        { name: "name", dataType: "string", nullable: false },
      ],
      features: [
        {
          clientId: "row_1",
          primaryKeyValues: { id: 1 },
          geometry: { type: "Point", coordinates: [116.32, 39.94] },
          properties: { id: 1, name: "点1" },
        },
        {
          clientId: "row_2",
          primaryKeyValues: { id: 2 },
          geometry: { type: "Point", coordinates: [116.35, 39.925] },
          properties: { id: 2, name: "点2" },
        },
      ],
      primaryKeys: ["id"],
      truncated: false,
      omittedRows: 0,
      warnings: [],
    }, { connectionId: "conn_1" });
    expect(canWriteBackSession(dbState.session).allowed).toBe(true);

    dbState = updateAttributesState(dbState, 0, { name: "点1_改" });
    dbState = deleteFeatureState(dbState, 1);
    dbState = addFeatureState(dbState, { type: "Point", coordinates: [116.39, 39.91] }, { name: "点3_新" });

    const wbInput = buildWriteBackInput(dbState);
    expect(wbInput.inserts).toHaveLength(1);
    expect(wbInput.updates).toHaveLength(1);
    expect(wbInput.deletes).toEqual([{ primaryKeyValues: { id: 2 } }]);

    const insertedClientId = wbInput.inserts[0]!.clientId;
    dbState = applyWriteBackResultState(dbState, {
      inserted: 1,
      updated: 1,
      deleted: 1,
      refreshedPrimaryKeys: [{ clientId: insertedClientId, primaryKeyValues: { id: 3 } }],
    });

    expect(dbState.session.deletedFeatures).toHaveLength(0);
    expect(dbState.session.features.every((f) => f.state === "unchanged")).toBe(true);
    const refreshedFeat = dbState.session.features.find((f) => f.clientId === insertedClientId);
    expect(refreshedFeat?.primaryKeyValues).toEqual({ id: 3 });
    expect(refreshedFeat?.properties.id).toBe(3);
  });
});

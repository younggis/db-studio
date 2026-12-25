import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";

vi.mock("react", () => ({
  default: {},
  useEffect: () => {},
  useMemo: (fn: () => unknown) => fn(),
  useRef: (init: unknown) => ({ current: init }),
  useState: (init: unknown) => [typeof init === "function" ? (init as () => unknown)() : init, () => {}],
}));
vi.mock("react/jsx-runtime", () => ({ jsx: () => null, jsxs: () => null, Fragment: () => null }));
vi.mock("react/jsx-dev-runtime", () => ({ jsxDEV: () => null, Fragment: () => null }));
vi.mock("antd", () => ({
  Alert: () => null,
  AutoComplete: () => null,
  Button: () => null,
  Checkbox: () => null,
  Divider: () => null,
  Input: () => null,
  InputNumber: () => null,
  Modal: () => null,
  Popconfirm: () => null,
  Segmented: () => null,
  Select: () => null,
  Space: () => null,
  Switch: () => null,
  Table: () => null,
  Tabs: () => null,
  Tag: () => null,
  Tooltip: () => null,
  message: { success: () => {}, error: () => {}, warning: () => {}, info: () => {} },
}));
vi.mock("lucide-react", () => ({
  CheckCircle2: () => null,
  Database: () => null,
  FilePlus2: () => null,
  FileUp: () => null,
  FolderOpen: () => null,
  Hand: () => null,
  Image: () => null,
  Magnet: () => null,
  MousePointer: () => null,
  Move: () => null,
  Pencil: () => null,
  Plus: () => null,
  Redo2: () => null,
  RefreshCw: () => null,
  Save: () => null,
  SearchCode: () => null,
  Sliders: () => null,
  Trash2: () => null,
  Undo2: () => null,
  Upload: () => null,
  Wrench: () => null,
}));
vi.mock("./GisEditMap", () => ({ default: () => null }));
vi.mock("./GisGeorefPanel", () => ({ default: () => null }));

import {
  EDITOR_ENCODING_OPTIONS,
  buildEditLoadFileOptions,
  canSubmitVectorFilePick,
  createInitialVectorFilePickState,
  executeSyncEditorMutation,
  formatDetectedEncodingSummary,
  hasPendingEncodingChange,
  parseVectorLoadEncodingError,
} from "./GisEditWorkspace";
import {
  DEFAULT_WGS84_EXTENT,
  addFeatureState,
  addGcpAndStartMapPickState,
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
  repairFeatureGeometryState,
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
    expect(dbState.session.undoStack).toHaveLength(0);
    expect(dbState.session.redoStack).toHaveLength(0);
    expect(dbState.session.features.every((f) => f.state === "unchanged")).toBe(true);
    const refreshedFeat = dbState.session.features.find((f) => f.clientId === insertedClientId);
    expect(refreshedFeat?.primaryKeyValues).toEqual({ id: 3 });
    expect(refreshedFeat?.properties.id).toBe(3);
  });

  it("parses encoding errors, builds editLoadFile retry options, and gates modal submission", () => {
    const presetValues = EDITOR_ENCODING_OPTIONS.map((o) => o.value);
    expect(presetValues).toContain("");
    expect(presetValues).toContain("UTF-8");
    expect(presetValues).toContain("CP936");
    expect(presetValues).toContain("GB18030");
    expect(presetValues).toContain("CP950");
    expect(presetValues).toContain("CP932");
    expect(presetValues).toContain("ISO-8859-1");

    // Structured GisEncodingBlockedError-like error
    const structured = parseVectorLoadEncodingError(Object.assign(new Error("blocked"), {
      code: "garbled-text-blocked",
      encodingIssue: {
        code: "garbled-text-blocked",
        layer: "roads",
        status: "irrecoverable",
        fields: ["name"],
        samples: [{ field: "name", before: "" }],
        message: "Detected 1 garbled text sample(s).",
      },
    }));
    expect(structured.isEncodingError).toBe(true);
    expect(structured.isGarbledBlocked).toBe(true);
    expect(structured.encodingIssue?.layer).toBe("roads");
    expect(structured.encodingIssue?.samples).toHaveLength(1);

    // Serialized sidecar error message (where only error.message survives IPC)
    const serializedBlocked = parseVectorLoadEncodingError(
      new Error("Detected 3 garbled text sample(s) containing irreversible replacement artifacts. Provide a clean source file or explicitly confirm continuing."),
      { layer: "parcels" },
    );
    expect(serializedBlocked.isEncodingError).toBe(true);
    expect(serializedBlocked.isGarbledBlocked).toBe(true);
    expect(serializedBlocked.encodingIssue).toMatchObject({
      code: "garbled-text-blocked",
      layer: "parcels",
      status: "irrecoverable",
    });

    // Uncertain source encoding error
    const uncertain = parseVectorLoadEncodingError(
      new Error("Source encoding is uncertain. Preview the attributes and specify --source-encoding before converting."),
    );
    expect(uncertain.isEncodingError).toBe(true);
    expect(uncertain.isGarbledBlocked).toBe(false);
    expect(uncertain.encodingIssue).toBeUndefined();

    // Non-encoding error should not trigger encoding recovery modal
    const nonEncoding = parseVectorLoadEncodingError(new Error("ENOENT: no such file or directory"));
    expect(nonEncoding.isEncodingError).toBe(false);
    expect(nonEncoding.isGarbledBlocked).toBe(false);

    // Retry options omit blank encoding and false acceptGarbledText
    expect(buildEditLoadFileOptions({ sourceLayer: "roads", sourceEncoding: "  ", acceptGarbledText: false })).toEqual({
      sourceLayer: "roads",
    });
    expect(buildEditLoadFileOptions({ sourceLayer: "roads", sourceEncoding: " CP936 ", acceptGarbledText: true })).toEqual({
      sourceLayer: "roads",
      sourceEncoding: "CP936",
      acceptGarbledText: true,
    });

    // Submission gating: blocked when encodingIssue present and neither encoding changed nor acceptGarbledText confirmed
    const blockedState = {
      ...createInitialVectorFilePickState(),
      open: true,
      filePath: "C:/data/roads.shp",
      layers: ["roads"],
      selectedLayer: "roads",
      sourceEncoding: "",
      inspectedEncoding: "",
      acceptGarbledText: false,
      encodingIssue: serializedBlocked.encodingIssue,
    };
    expect(hasPendingEncodingChange(blockedState)).toBe(false);
    expect(canSubmitVectorFilePick(blockedState)).toBe(false);

    // Switching sourceEncoding unblocks retry
    const retryWithEncoding = { ...blockedState, sourceEncoding: "GBK" };
    expect(hasPendingEncodingChange(retryWithEncoding)).toBe(true);
    expect(canSubmitVectorFilePick(retryWithEncoding)).toBe(true);

    // Confirming acceptGarbledText unblocks retry
    const retryConfirmed = { ...blockedState, acceptGarbledText: true };
    expect(canSubmitVectorFilePick(retryConfirmed)).toBe(true);

    // Summary formatting
    expect(formatDetectedEncodingSummary({
      detectedEncoding: "CP936",
      source: "heuristic",
      confidence: 0.92,
      warnings: [],
    })).toContain("92%");
    expect(formatDetectedEncodingSummary({
      source: "unknown",
      confidence: null,
      warnings: [],
    })).toContain("未能识别");
  });

  it("does not prematurely solve with (0,0) or corrupt viewExtent when adding 3rd GCP via addGcpAndStartMapPickState", () => {
    let state = createNewLayerEditorState({
      layerName: "georef_pick_test",
      geometryType: "Polygon",
      crs: "EPSG:4326",
    });
    state = setReferenceImageState(state, {
      path: "ref.png",
      width: 200,
      height: 100,
      dataUrl: "data:image/png;base64,",
      format: "png",
    });
    state = addGcpState(state, { pixelX: 0, pixelY: 0, mapX: 116.3, mapY: 39.95 }).state;
    state = addGcpState(state, { pixelX: 200, pixelY: 0, mapX: 116.5, mapY: 39.95 }).state;
    const extentBeforeThirdImageClick = { ...state.viewExtent };

    // Clicking reference image for the 3rd GCP starts map pick without a map coordinate yet.
    state = addGcpAndStartMapPickState(state, { pixelX: 200, pixelY: 100 });
    expect(state.toolMode).toBe("pick_gcp");
    expect(state.georef.pickingGcpId).toBe("gcp_3");
    expect(state.georef.solution).toBeNull();
    expect(state.georef.hasAutoFitted).toBe(false);
    expect(state.viewExtent).toEqual(extentBeforeThirdImageClick);

    // Completing map pick solves georef and auto-fits to the true Beijing extent (not [0,0]..[116.5,40]).
    state = assignMapPointToPickingGcpState(state, 116.5, 39.85);
    expect(state.georef.solution).not.toBeNull();
    expect(state.georef.hasAutoFitted).toBe(true);
    expect(state.viewExtent.minX).toBeGreaterThan(116);
    expect(state.viewExtent.minY).toBeGreaterThan(39);

    // Rapid double-click safety: second image click while pending updates the pending GCP instead of adding a duplicate,
    // and second map click after pickingGcpId cleared is a safe no-op.
    const beforeDoubleClickCount = state.georef.gcps.length;
    state = addGcpAndStartMapPickState(state, { pixelX: 10, pixelY: 10 });
    state = addGcpAndStartMapPickState(state, { pixelX: 12, pixelY: 14 });
    expect(state.georef.gcps).toHaveLength(beforeDoubleClickCount + 1);
    expect(state.georef.gcps[beforeDoubleClickCount]?.pixelX).toBe(12);
    expect(state.georef.gcps[beforeDoubleClickCount]?.pixelY).toBe(14);
    expect(state.georef.gcps[beforeDoubleClickCount]?.enabled).toBe(false);

    state = assignMapPointToPickingGcpState(state, 116.31, 39.94);
    const afterFirstMapClick = state;
    state = assignMapPointToPickingGcpState(state, 116.31, 39.94);
    expect(state).toBe(afterFirstMapClick);
  });

  it("synchronously catches validation errors in executeSyncEditorMutation without corrupting state or committing", () => {
    const initial = createNewLayerEditorState({
      layerName: "sync_guard",
      geometryType: "Polygon",
      crs: "EPSG:4326",
      fields: [{ name: "title", dataType: "String", nullable: false, defaultValue: "默认" }],
    });
    const withFeat = addFeatureState(initial, {
      type: "Polygon",
      coordinates: [[[116.3, 39.9], [116.31, 39.9], [116.31, 39.91], [116.3, 39.9]]],
    });
    const stateRef = { current: withFeat };
    const committed: typeof withFeat[] = [];
    const errors: string[] = [];

    // 1. Failing schema update (reserved geometry field name)
    const schemaFail = executeSyncEditorMutation(
      stateRef,
      (next) => committed.push(next),
      (prev) => updateFieldSchemaState(prev, [{ name: "geom", dataType: "String", nullable: true }]),
      "字段架构校验失败",
      (msg) => errors.push(msg),
    );
    expect(schemaFail.ok).toBe(false);
    expect(committed).toHaveLength(0);
    expect(stateRef.current).toBe(withFeat);
    expect(errors).toHaveLength(1);

    // 2. Failing non-nullable attribute update
    const attrFail = executeSyncEditorMutation(
      stateRef,
      (next) => committed.push(next),
      (prev) => updateAttributesState(prev, 0, { title: null }),
      "更新属性失败",
      (msg) => errors.push(msg),
    );
    expect(attrFail.ok).toBe(false);
    expect(committed).toHaveLength(0);
    expect(stateRef.current).toBe(withFeat);
    expect(errors).toHaveLength(2);

    // 3. Failing geometry repair (missing feature)
    const repairFail = executeSyncEditorMutation(
      stateRef,
      (next) => committed.push(next),
      (prev) => repairFeatureGeometryState(prev, 99),
      "自动修复几何失败",
      (msg) => errors.push(msg),
    );
    expect(repairFail.ok).toBe(false);
    expect(committed).toHaveLength(0);
    expect(errors).toHaveLength(3);

    // 4. Valid mutation commits synchronously and updates stateRef.current immediately
    const okRes = executeSyncEditorMutation(
      stateRef,
      (next) => committed.push(next),
      (prev) => updateAttributesState(prev, 0, { title: "已更新" }),
      "更新属性失败",
      (msg) => errors.push(msg),
    );
    expect(okRes.ok).toBe(true);
    expect(committed).toHaveLength(1);
    expect(stateRef.current.session.features[0]?.properties.title).toBe("已更新");
    expect(errors).toHaveLength(3);
  });
});

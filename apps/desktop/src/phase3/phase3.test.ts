import { describe, expect, it } from "vitest";
import {
  boxSelectFeatures,
  createSpatialSelectionState,
  filterVisibleRowsBySelection,
  makeFeatureUid,
  selectFeatures,
  summarizeLayerSamplingNotice,
  type SpatialFeatureRecord,
  type SpatialLayerOverlay,
} from "./spatial-sync";
import { generatePostgisSpatialSqlDraft } from "./map-to-sql";
import { exportQaIssuesToGeoJson, runSpatialQaCheck } from "./spatial-qa";
import {
  buildSpatialRepairPreview,
  classifyRepairCommitOutcome,
  verifyRepairBatchBeforeCommit,
} from "./repair-diff";
import { revalidateSpatialTemplate, type SpatialPipelineTemplate } from "./spatial-templates";

describe("Phase 3 — C1 SQL/Table/Map Bidirectional Sync", () => {
  it("isolates identical primary keys across different query results and survives sorting/filtering", () => {
    const uidA = makeFeatureUid("result-A", 0);
    const uidB = makeFeatureUid("result-B", 0);
    expect(uidA).not.toBe(uidB);

    const layerA: SpatialLayerOverlay = {
      resultId: "result-A",
      name: "道路修复前",
      color: "#1677ff",
      visible: true,
      sampled: true,
      totalSourceRows: 5000,
      nullGeometryCount: 2,
      features: [
        { resultId: "result-A", sourceRowIndex: 0, properties: { id: 10 }, geometry: { type: "Point", coordinates: [116.4, 39.9] }, bbox: [116.4, 39.9, 116.4, 39.9] },
        { resultId: "result-A", sourceRowIndex: 1, properties: { id: 11 }, geometry: { type: "Point", coordinates: [120.0, 30.0] }, bbox: [120.0, 30.0, 120.0, 30.0] },
      ],
    };

    const hits = boxSelectFeatures([layerA], [116.0, 39.0, 117.0, 40.0]);
    expect(hits).toEqual([uidA]);

    const sel = { ...selectFeatures(createSpatialSelectionState(), hits, "map"), showSelectedOnly: true };
    // Even if rows are reversed (sorted), filter uses sourceRowIndex, never display index
    const sortedRows = [layerA.features[1]!, layerA.features[0]!];
    const visible = filterVisibleRowsBySelection("result-A", sortedRows, sel);
    expect(visible).toHaveLength(1);
    expect(visible[0]?.sourceRowIndex).toBe(0);

    const notice = summarizeLayerSamplingNotice(layerA);
    expect(notice).toContain("采样");
    expect(notice).toContain("空几何");
  });
});

describe("Phase 3 — C2 Map-to-SQL Draft Generator", () => {
  it("generates PostGIS draft with metadata and blocks when SRID is unknown", () => {
    const draft = generatePostgisSpatialSqlDraft({
      schema: "public",
      table: "roads",
      geomColumn: "geom",
      srid: 4326,
      predicate: "dwithin",
      shape: { kind: "point-radius", x: 116.4, y: 39.9, radiusMeters: 250 },
    });
    expect(draft.autoExecute).toBe(false);
    expect(draft.sql).toContain("ST_DWithin");
    expect(draft.sql).toContain("::geography");
    expect(draft.distanceUnit).toContain("米");

    expect(() =>
      generatePostgisSpatialSqlDraft({
        schema: "public",
        table: "roads",
        geomColumn: "geom",
        srid: null,
        predicate: "intersects",
        shape: { kind: "bbox", minX: 0, minY: 0, maxX: 1, maxY: 1 },
      }),
    ).toThrow(/SRID/);
  });
});

describe("Phase 3 — C3 Spatial QA & C4 Repair Preview/Diff", () => {
  it("detects all 5 QA rules, previews repairs immutably, re-checks, and verifies optimistic concurrency", () => {
    const unclosedPoly: SpatialFeatureRecord = {
      resultId: "r1",
      sourceRowIndex: 0,
      properties: { road_id: "R1", name: "长安街" },
      geometry: { type: "Polygon", coordinates: [[[0, 0], [1, 0], [1, 1], [0, 1]]] }, // unclosed!
      srid: 3857, // wrong SRID vs expected 4326
    };
    const nullGeom: SpatialFeatureRecord = {
      resultId: "r1",
      sourceRowIndex: 1,
      properties: { road_id: "", name: "空几何路" },
      geometry: null,
      srid: 4326,
    };
    const dupA: SpatialFeatureRecord = {
      resultId: "r1",
      sourceRowIndex: 2,
      properties: { road_id: "R2" },
      geometry: { type: "Point", coordinates: [10, 20] },
      srid: 4326,
    };
    const dupB: SpatialFeatureRecord = {
      resultId: "r1",
      sourceRowIndex: 3,
      properties: { road_id: "R3" },
      geometry: { type: "Point", coordinates: [10, 20] },
      srid: 4326,
    };

    const features = [unclosedPoly, nullGeom, dupA, dupB];
    const qa = runSpatialQaCheck(features, { expectedSrid: 4326, requiredFields: ["road_id"] });
    expect(qa.countsByRule["null-geometry"]).toBe(1);
    expect(qa.countsByRule["invalid-geometry"]).toBe(1);
    expect(qa.countsByRule["duplicate-feature"]).toBe(1);
    expect(qa.countsByRule["anomalous-srid"]).toBe(1);
    expect(qa.countsByRule["required-fields"]).toBe(1);

    const geojson = JSON.parse(exportQaIssuesToGeoJson(features, qa));
    expect(geojson.type).toBe("FeatureCollection");
    expect(geojson.features).toHaveLength(qa.issueCount);

    // C4 Repair Preview must NOT mutate source unclosedPoly
    const plan = buildSpatialRepairPreview(features, { expectedSrid: 4326, requiredFields: ["road_id"] });
    expect((unclosedPoly.geometry!.coordinates as number[][][])[0]).toHaveLength(4); // untouched!
    expect(plan.afterQa.countsByRule["invalid-geometry"]).toBe(0);
    expect(plan.afterQa.countsByRule["anomalous-srid"]).toBe(0);

    // Optimistic concurrency check detects concurrent mutation
    const mutated = features.map((f, i) => (i === 0 ? { ...f, properties: { road_id: "R1-changed" } } : f));
    const verify = verifyRepairBatchBeforeCommit(plan, mutated);
    expect(verify.ok).toBe(false);
    expect(verify.staleUids).toEqual([makeFeatureUid("r1", 0)]);

    const report = classifyRepairCommitOutcome(plan.batchId, {
      staleUids: verify.staleUids,
      succeededUids: [],
      failedUids: [],
      rolledBack: false,
    });
    expect(report.status).toBe("not-executed");
  });
});

describe("Phase 3 — C5 Spatial Processing Templates", () => {
  it("re-validates fields, CRS, and edition support when datasource changes", () => {
    const tpl: SpatialPipelineTemplate = {
      id: "tpl-1",
      name: "道路质检修复流程",
      expectedSrid: 4326,
      steps: [
        { stepId: "s1", title: "质检", kind: "qa-check", toolName: "check", riskLevel: "L1", params: {}, requiredFields: ["road_id"], requiresCrs: true },
        { stepId: "s2", title: "原生GPU核密度", kind: "analysis", toolName: "gpu_kde", riskLevel: "L2", params: {}, supportedEditions: ["rust"] },
      ],
      createdAt: 1,
      updatedAt: 1,
    };

    const res = revalidateSpatialTemplate(tpl, { fields: ["other_id"], srid: 3857, edition: "web" });
    expect(res.valid).toBe(false);
    expect(res.missingFields).toEqual(["road_id"]);
    expect(res.crsMismatch).toBe(true);
    expect(res.unsupportedSteps).toHaveLength(1);
  });
});

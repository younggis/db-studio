// C4: Spatial Repair Preview, Optimistic Commit Verification & Version Diff
// - Preview NEVER mutates source features
// - Computes before/after geometry overlays, attribute diffs, affected records & skip reasons
// - Pre-commit optimistic concurrency check detects stale source records
// - Distinguishes committed / rolled-back / partial / not-executed with batchId traceability

import { makeFeatureUid, type GeoJsonGeometry, type SpatialFeatureRecord } from "./spatial-sync";
import { runSpatialQaCheck, type SpatialQaConfig, type SpatialQaReport } from "./spatial-qa";

export interface RepairCandidate {
  featureUid: string;
  sourceRowIndex: number;
  beforeGeometry: GeoJsonGeometry | null;
  afterGeometry: GeoJsonGeometry | null;
  attributeChanges: Array<{ field: string; before: unknown; after: unknown }>;
  action: "repaired" | "skipped";
  skipReason?: string;
}

export interface RepairPreviewPlan {
  batchId: string;
  createdAt: number;
  sourceFingerprints: Record<string, string>;
  candidates: RepairCandidate[];
  repairedFeatures: SpatialFeatureRecord[];
  beforeQa: SpatialQaReport;
  afterQa: SpatialQaReport;
}

export type RepairCommitStatus = "committed" | "rolled-back" | "partial" | "not-executed";

export interface RepairCommitReport {
  batchId: string;
  status: RepairCommitStatus;
  succeededUids: string[];
  failedUids: string[];
  staleUids: string[];
  message: string;
}

function fingerprintRecord(f: SpatialFeatureRecord): string {
  return JSON.stringify({ g: f.geometry, p: f.properties, s: f.srid });
}

function tryClosePolygonRing(geom: GeoJsonGeometry): GeoJsonGeometry | null {
  if (geom.type !== "Polygon") return null;
  const rings = geom.coordinates as number[][][];
  let changed = false;
  const fixedRings = rings.map((ring) => {
    if (!Array.isArray(ring) || ring.length < 3) return ring;
    const first = ring[0]!;
    const last = ring[ring.length - 1]!;
    if (first[0] !== last[0] || first[1] !== last[1]) {
      changed = true;
      return [...ring.map((p) => [...p]), [...first]];
    }
    return ring.map((p) => [...p]);
  });
  return changed ? { type: "Polygon", coordinates: fixedRings } : null;
}

/**
 * Generates an immutable repair preview (auto-closes unclosed polygon rings, sets expected SRID if missing).
 * NEVER mutates the input `features` array or objects.
 */
export function buildSpatialRepairPreview(
  features: SpatialFeatureRecord[],
  qaConfig: SpatialQaConfig = {},
): RepairPreviewPlan {
  const batchId = `repair-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
  const beforeQa = runSpatialQaCheck(features, qaConfig);
  const sourceFingerprints: Record<string, string> = {};
  const candidates: RepairCandidate[] = [];
  const repairedFeatures: SpatialFeatureRecord[] = [];

  for (const f of features) {
    const uid = makeFeatureUid(f.resultId, f.sourceRowIndex);
    sourceFingerprints[uid] = fingerprintRecord(f);

    if (!f.geometry) {
      candidates.push({
        featureUid: uid,
        sourceRowIndex: f.sourceRowIndex,
        beforeGeometry: null,
        afterGeometry: null,
        attributeChanges: [],
        action: "skipped",
        skipReason: "空几何无法自动修复，需人工补绘或删除",
      });
      repairedFeatures.push({ ...f, properties: { ...f.properties } });
      continue;
    }

    const fixedGeom = tryClosePolygonRing(f.geometry);
    const sridFixed =
      qaConfig.expectedSrid !== undefined &&
      (f.srid === null || f.srid === undefined || f.srid !== qaConfig.expectedSrid);

    if (fixedGeom || sridFixed) {
      const nextGeom = fixedGeom ?? f.geometry;
      const nextSrid = sridFixed ? qaConfig.expectedSrid : f.srid;
      const attrChanges = sridFixed
        ? [{ field: "__srid", before: f.srid ?? null, after: nextSrid }]
        : [];
      candidates.push({
        featureUid: uid,
        sourceRowIndex: f.sourceRowIndex,
        beforeGeometry: f.geometry,
        afterGeometry: nextGeom,
        attributeChanges: attrChanges,
        action: "repaired",
      });
      repairedFeatures.push({
        ...f,
        geometry: nextGeom,
        srid: nextSrid,
        properties: { ...f.properties },
      });
    } else {
      repairedFeatures.push({ ...f, properties: { ...f.properties } });
    }
  }

  const afterQa = runSpatialQaCheck(repairedFeatures, qaConfig);

  return {
    batchId,
    createdAt: Date.now(),
    sourceFingerprints,
    candidates,
    repairedFeatures,
    beforeQa,
    afterQa,
  };
}

/**
 * Optimistic concurrency check before committing a repair batch.
 */
export function verifyRepairBatchBeforeCommit(
  plan: RepairPreviewPlan,
  latestFeatures: SpatialFeatureRecord[],
): { ok: boolean; staleUids: string[] } {
  const latestMap = new Map<string, string>();
  for (const f of latestFeatures) {
    latestMap.set(makeFeatureUid(f.resultId, f.sourceRowIndex), fingerprintRecord(f));
  }
  const staleUids: string[] = [];
  for (const cand of plan.candidates) {
    if (cand.action !== "repaired") continue;
    const expected = plan.sourceFingerprints[cand.featureUid];
    const actual = latestMap.get(cand.featureUid);
    if (expected !== actual) {
      staleUids.push(cand.featureUid);
    }
  }
  return { ok: staleUids.length === 0, staleUids };
}

export function classifyRepairCommitOutcome(
  batchId: string,
  opts: {
    staleUids?: string[];
    succeededUids: string[];
    failedUids: string[];
    rolledBack: boolean;
  },
): RepairCommitReport {
  const staleUids = opts.staleUids ?? [];
  if (staleUids.length > 0) {
    return {
      batchId,
      status: "not-executed",
      succeededUids: [],
      failedUids: [],
      staleUids,
      message: `提交前校验发现 ${staleUids.length} 条源记录已发生变化，已中止本次批次提交`,
    };
  }
  if (opts.failedUids.length === 0) {
    return {
      batchId,
      status: "committed",
      succeededUids: opts.succeededUids,
      failedUids: [],
      staleUids: [],
      message: `批次 ${batchId} 提交成功，共修复 ${opts.succeededUids.length} 条记录`,
    };
  }
  if (opts.rolledBack) {
    return {
      batchId,
      status: "rolled-back",
      succeededUids: [],
      failedUids: opts.failedUids,
      staleUids: [],
      message: `批次 ${batchId} 写入失败并已回滚（失败 ${opts.failedUids.length} 条）`,
    };
  }
  return {
    batchId,
    status: "partial",
    succeededUids: opts.succeededUids,
    failedUids: opts.failedUids,
    staleUids: [],
    message: `批次 ${batchId} 部分完成：成功 ${opts.succeededUids.length} 条，失败 ${opts.failedUids.length} 条，请按批次号核查`,
  };
}

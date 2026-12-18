import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  bd09ToGcj02,
  bd09ToWgs84,
  gcj02ToBd09,
  gcj02ToWgs84,
  parseChinaCustomCrs,
  planChinaCrsTransform,
  transformGeoJsonGeometry,
  transformGeoJsonSeqFile,
  wgs84ToBd09,
  wgs84ToGcj02,
} from "./china-crs.js";

describe("China CRS parsing and planning", () => {
  it("recognizes GCJ02 and BD09 aliases", () => {
    expect(parseChinaCustomCrs("GCJ02")).toBe("GCJ02");
    expect(parseChinaCustomCrs("gcj-02")).toBe("GCJ02");
    expect(parseChinaCustomCrs("火星坐标系")).toBe("GCJ02");
    expect(parseChinaCustomCrs("BD09")).toBe("BD09");
    expect(parseChinaCustomCrs("BD-09LL")).toBe("BD09");
    expect(parseChinaCustomCrs("百度坐标系")).toBe("BD09");
    expect(parseChinaCustomCrs("EPSG:4326")).toBeNull();
  });

  it("plans BD09 -> GCJ02, BD09 -> WGS84, and projected -> GCJ02 conversions", () => {
    expect(planChinaCrsTransform("EPSG:4326", "EPSG:3857")).toBeNull();

    const bdToGcj = planChinaCrsTransform("BD09", "GCJ02");
    expect(bdToGcj).toMatchObject({
      fromKind: "BD09",
      toKind: "GCJ02",
      needsCoordinateShift: true,
      preReprojectToWgs84: false,
      postStageTargetCrs: "EPSG:4326",
    });

    const bdToMercator = planChinaCrsTransform("BD09", "EPSG:3857");
    expect(bdToMercator).toMatchObject({
      fromKind: "BD09",
      toKind: "WGS84",
      needsCoordinateShift: true,
      preReprojectToWgs84: false,
      postStageTargetCrs: "EPSG:3857",
    });

    const mercatorToBd = planChinaCrsTransform("EPSG:3857", "BD09");
    expect(mercatorToBd).toMatchObject({
      fromKind: "WGS84",
      toKind: "BD09",
      needsCoordinateShift: true,
      preReprojectToWgs84: true,
      preStageSourceCrs: "EPSG:3857",
      postStageTargetCrs: "EPSG:4326",
    });
  });
});

describe("China CRS coordinate math", () => {
  // Chengdu Tianfu Square (WGS84)
  const wgsLng = 104.065735;
  const wgsLat = 30.657462;

  it("round-trips WGS84 <-> GCJ02 with sub-meter precision", () => {
    const [gcjLng, gcjLat] = wgs84ToGcj02(wgsLng, wgsLat);
    expect(Math.abs(gcjLng - wgsLng)).toBeGreaterThan(0.001);
    expect(Math.abs(gcjLat - wgsLat)).toBeGreaterThan(0.001);

    const [backLng, backLat] = gcj02ToWgs84(gcjLng, gcjLat);
    expect(Math.abs(backLng - wgsLng)).toBeLessThan(1e-8);
    expect(Math.abs(backLat - wgsLat)).toBeLessThan(1e-8);
  });

  it("round-trips WGS84 <-> BD09 and GCJ02 <-> BD09 accurately", () => {
    const [bdLng, bdLat] = wgs84ToBd09(wgsLng, wgsLat);
    const [gcjLng, gcjLat] = bd09ToGcj02(bdLng, bdLat);
    const [bdAgainLng, bdAgainLat] = gcj02ToBd09(gcjLng, gcjLat);
    expect(Math.abs(bdAgainLng - bdLng)).toBeLessThan(1e-6);
    expect(Math.abs(bdAgainLat - bdLat)).toBeLessThan(1e-6);

    const [backLng, backLat] = bd09ToWgs84(bdLng, bdLat);
    expect(Math.abs(backLng - wgsLng)).toBeLessThan(1e-5);
    expect(Math.abs(backLat - wgsLat)).toBeLessThan(1e-5);
  });

  it("leaves coordinates outside China unchanged for WGS84 <-> GCJ02", () => {
    expect(wgs84ToGcj02(-122.4194, 37.7749)).toEqual([-122.4194, 37.7749]);
    expect(gcj02ToWgs84(-122.4194, 37.7749)).toEqual([-122.4194, 37.7749]);
  });
});

describe("GeoJSON geometry and GeoJSONSeq streaming transformation", () => {
  it("transforms Point, LineString, Polygon with holes, MultiPolygon, and GeometryCollection while preserving Z/M", () => {
    const pt = { type: "Point", coordinates: [104.065735, 30.657462, 512.5] };
    const shiftedPt = transformGeoJsonGeometry(pt, "WGS84", "GCJ02") as { coordinates: number[] };
    expect(shiftedPt.coordinates[2]).toBe(512.5);
    expect(shiftedPt.coordinates[0]).not.toBe(104.065735);

    const collection = {
      type: "GeometryCollection",
      geometries: [
        { type: "LineString", coordinates: [[104.06, 30.65], [104.07, 30.66]] },
        {
          type: "Polygon",
          coordinates: [
            [[104.05, 30.64], [104.08, 30.64], [104.08, 30.67], [104.05, 30.67], [104.05, 30.64]],
            [[104.06, 30.65], [104.07, 30.65], [104.07, 30.66], [104.06, 30.66], [104.06, 30.65]],
          ],
        },
        {
          type: "MultiPolygon",
          coordinates: [
            [[[104.05, 30.64], [104.06, 30.64], [104.06, 30.65], [104.05, 30.64]]],
          ],
        },
      ],
    };

    const bdCollection = transformGeoJsonGeometry(collection, "WGS84", "BD09");
    const back = transformGeoJsonGeometry(bdCollection, "BD09", "WGS84") as typeof collection;
    const origRing = (collection.geometries[1] as { coordinates: number[][][] }).coordinates[1]!;
    const backRing = (back.geometries[1] as { coordinates: number[][][] }).coordinates[1]!;
    expect(Math.abs(backRing[0]![0]! - origRing[0]![0]!)).toBeLessThan(1e-5);
    expect(Math.abs(backRing[0]![1]! - origRing[0]![1]!)).toBeLessThan(1e-5);
  });

  it("stream-transforms a GeoJSONSeq file line by line", async () => {
    const dir = await mkdtemp(path.join(os.tmpdir(), "dbstudio-china-crs-"));
    try {
      const input = path.join(dir, "in.geojsonl");
      const output = path.join(dir, "out.geojsonl");
      const lines = [
        JSON.stringify({ type: "Feature", properties: { name: "点" }, geometry: { type: "Point", coordinates: [104.065735, 30.657462] } }),
        JSON.stringify({ type: "Feature", properties: { name: "线" }, geometry: { type: "LineString", coordinates: [[104.06, 30.65], [104.07, 30.66]] } }),
        JSON.stringify({ type: "Feature", properties: { name: "空" }, geometry: null }),
      ];
      await writeFile(input, `${lines.join("\n")}\n`, "utf8");
      await transformGeoJsonSeqFile(input, output, "BD09", "GCJ02");
      const outLines = (await readFile(output, "utf8")).trim().split(/\r?\n/).map((line) => JSON.parse(line));
      expect(outLines).toHaveLength(3);
      expect(outLines[0].properties.name).toBe("点");
      expect(outLines[0].geometry.coordinates[0]).not.toBe(104.065735);
      expect(outLines[2].geometry).toBeNull();
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});

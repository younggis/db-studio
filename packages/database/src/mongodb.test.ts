import { describe, expect, it } from "vitest";
import { ObjectId } from "mongodb";
import {
  buildMongoGeoFilter,
  geoJsonToMongoDocuments,
  mongoConfigFromEnvironment,
  mongoDocumentsToGeoJson,
  parseMongoEjson,
  parseMongoJson,
  parseMongoUri,
  stringifyMongoJson,
} from "./mongodb.js";

describe("parseMongoUri", () => {
  it("parses multi-host replicaSet URIs with encoded credentials and query options", () => {
    const uri = "mongodb://root:Mondb%402026@10.110.39.199:27017,10.110.39.200:27017,10.110.39.201:27017/ans_platform?authSource=admin&authMechanism=SCRAM-SHA-1&maxPoolSize=20&w=majority&retryWrites=false&replicaSet=rs0";
    expect(parseMongoUri(uri)).toEqual({
      protocol: "mongodb:",
      hosts: ["10.110.39.199:27017", "10.110.39.200:27017", "10.110.39.201:27017"],
      hostList: "10.110.39.199:27017,10.110.39.200:27017,10.110.39.201:27017",
      database: "ans_platform",
    });
    expect(mongoConfigFromEnvironment({ MONGODB_URI: uri })).toMatchObject({
      uri,
      database: "ans_platform",
    });
  });

  it("supports IPv6 hosts and rejects empty or malformed hosts", () => {
    expect(parseMongoUri("mongodb://[::1]:27017/test_db")).toEqual({
      protocol: "mongodb:",
      hosts: ["[::1]:27017"],
      hostList: "[::1]:27017",
      database: "test_db",
    });
    expect(() => parseMongoUri("mongodb:///ans_platform")).toThrow("at least one host");
    expect(() => parseMongoUri("mongodb://host1:27017,/ans_platform")).toThrow("empty host");
    expect(() => parseMongoUri("mongodb://host1:99999/ans_platform")).toThrow("invalid host or port");
    expect(() => parseMongoUri("mongodb+srv://a.example.com,b.example.com/db")).toThrow("exactly one host");
    expect(() => parseMongoUri("postgres://localhost/demo")).toThrow("mongodb://");
  });
});

describe("mongoConfigFromEnvironment", () => {
  it("reads a MongoDB URI and database without rewriting its credentials", () => {
    expect(mongoConfigFromEnvironment({
      DBSTUDIO_MONGODB_URL: "mongodb://reader:p%40ss@localhost:27018/sample?authSource=admin",
    })).toEqual({
      uri: "mongodb://reader:p%40ss@localhost:27018/sample?authSource=admin",
      database: "sample",
      connectTimeoutMS: 10_000,
    });
  });

  it("supports a separate default database and rejects invalid configuration", () => {
    expect(mongoConfigFromEnvironment({
      MONGODB_URI: "mongodb+srv://reader:secret@cluster.example.net/",
      MONGODB_DATABASE: "demo",
      MONGODB_CONNECT_TIMEOUT_MS: "5000",
    })).toMatchObject({ database: "demo", connectTimeoutMS: 5000 });
    expect(() => mongoConfigFromEnvironment({})).toThrow("Configure MongoDB");
    expect(() => mongoConfigFromEnvironment({ MONGODB_URI: "postgres://localhost/demo" })).toThrow("mongodb://");
    expect(() => mongoConfigFromEnvironment({ MONGODB_URI: "mongodb://localhost", MONGODB_CONNECT_TIMEOUT_MS: "0" }))
      .toThrow("between 1 and 120000");
  });
});

describe("MongoDB JSON and BSON Extended JSON", () => {
  it("parses document arrays and round-trips ObjectId values as Extended JSON", () => {
    const id = new ObjectId("507f1f77bcf86cd799439011");
    const encoded = stringifyMongoJson([{ _id: id, label: "中文" }]);
    const parsed = parseMongoJson(encoded);

    expect(parsed[0]?._id).toEqual(id);
    expect(parsed[0]?.label).toBe("中文");
    expect(parseMongoEjson('{"$oid":"507f1f77bcf86cd799439011"}')).toBeInstanceOf(ObjectId);
    expect(() => parseMongoJson("[1, null]")).toThrow("document objects");
  });
});

describe("MongoDB GeoJSON support", () => {
  const point = { type: "Point", coordinates: [121.5, 31.2] };

  it("converts GeoJSON Features to documents and back with a configurable geometry field", () => {
    const documents = geoJsonToMongoDocuments({
      type: "FeatureCollection",
      features: [{ type: "Feature", id: "road-1", geometry: point, properties: { name: "道路一号", rank: 1 } }],
    }, "location.geometry");
    expect(documents).toEqual([{ name: "道路一号", rank: 1, location: { geometry: point }, _id: "road-1" }]);
    expect(mongoDocumentsToGeoJson(documents, "location.geometry")).toEqual({
      type: "FeatureCollection",
      features: [{ type: "Feature", id: "road-1", geometry: point, properties: { name: "道路一号", rank: 1 } }],
    });
  });

  it("places a standalone Geometry into a nested field path", () => {
    expect(geoJsonToMongoDocuments(point, "location.geometry")).toEqual([
      { location: { geometry: point } },
    ]);
  });

  it("builds native spatial filters and rejects invalid fields or geometry", () => {
    expect(buildMongoGeoFilter("location.geometry", { type: "Feature", geometry: point }, "intersects"))
      .toEqual({ "location.geometry": { $geoIntersects: { $geometry: point } } });
    expect(() => buildMongoGeoFilter("location.$where", point)).toThrow("field path");
    expect(() => buildMongoGeoFilter("geometry", { type: "Point", coordinates: "bad" })).toThrow("GeoJSON Geometry");
    expect(() => geoJsonToMongoDocuments({ type: "FeatureCollection", features: [null] })).toThrow("Geometry, Feature, or FeatureCollection");
  });
});

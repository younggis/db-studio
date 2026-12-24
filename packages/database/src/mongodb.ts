import { BSON, MongoClient, type Document, type FindOptions, type Sort } from "mongodb";
import { diagnoseMongoConnectionError } from "./connection-diagnostics.js";

const { EJSON } = BSON;

export type MongoDocument = Record<string, unknown>;

export interface MongoConnectionConfig {
  uri: string;
  database?: string;
  connectTimeoutMS?: number;
}

export interface MongoFindOptions {
  filter?: MongoDocument;
  projection?: MongoDocument;
  sort?: MongoDocument;
  skip?: number;
  limit?: number;
}

export interface MongoIndexMetadata {
  name: string;
  key: Record<string, unknown>;
  unique: boolean;
  sparse: boolean;
  twoDSphere: boolean;
  expireAfterSeconds?: number;
  hidden?: boolean;
  partialFilterExpression?: MongoDocument;
}

export type MongoGeoRelation = "within" | "intersects";

export function buildMongoGeoFilter(
  field: string,
  geometry: unknown,
  relation: MongoGeoRelation = "within",
): MongoDocument {
  validateMongoFieldPath(field);
  const value = isDocument(geometry) && geometry.type === "Feature" ? geometry.geometry : geometry;
  if (!isGeoJsonGeometry(value)) throw new Error("Spatial query geometry must be a GeoJSON Geometry or Feature.");
  return { [field]: { [relation === "within" ? "$geoWithin" : "$geoIntersects"]: { $geometry: value } } };
}

export function geoJsonToMongoDocuments(value: unknown, geometryField = "geometry"): MongoDocument[] {
  validateMongoFieldPath(geometryField);
  const features = isDocument(value) && value.type === "FeatureCollection"
    ? value.features
    : [value];
  if (!Array.isArray(features)) throw new Error("GeoJSON FeatureCollection must contain a features array.");
  return features.map((feature) => {
    if (isDocument(feature) && feature.type === "Feature") {
      if (feature.geometry !== null && !isGeoJsonGeometry(feature.geometry)) {
        throw new Error("GeoJSON Feature geometry is invalid.");
      }
      const properties = feature.properties === null ? {} : feature.properties;
      if (!isDocument(properties)) throw new Error("GeoJSON Feature properties must be an object or null.");
      const document: MongoDocument = { ...properties };
      setFieldPath(document, geometryField, feature.geometry);
      if (feature.id !== undefined) document._id = feature.id;
      return document;
    }
    if (isGeoJsonGeometry(feature)) {
      const document: MongoDocument = {};
      setFieldPath(document, geometryField, feature);
      return document;
    }
    throw new Error("GeoJSON import must be a Geometry, Feature, or FeatureCollection.");
  });
}

export function mongoDocumentsToGeoJson(
  documents: MongoDocument[], geometryField = "geometry",
): { type: "FeatureCollection"; features: MongoDocument[] } {
  validateMongoFieldPath(geometryField);
  return {
    type: "FeatureCollection",
    features: documents.map((document) => {
      const geometry = readFieldPath(document, geometryField);
      if (geometry !== null && geometry !== undefined && !isGeoJsonGeometry(geometry)) {
        throw new Error(`MongoDB field '${geometryField}' is not a GeoJSON Geometry.`);
      }
      const properties = { ...document };
      delete properties._id;
      deleteFieldPath(properties, geometryField);
      const feature: MongoDocument = { type: "Feature", geometry: geometry ?? null, properties };
      if (document._id !== undefined) feature.id = geoJsonId(document._id);
      return feature;
    }),
  };
}

export interface ParsedMongoUri {
  protocol: "mongodb:" | "mongodb+srv:";
  hosts: string[];
  hostList: string;
  database?: string;
}

export function parseMongoUri(rawUri: string): ParsedMongoUri {
  const uri = rawUri.trim();
  const match = /^(mongodb(?:\+srv)?):\/\/([^/?#]*)([^?#]*)(?:\?([^#]*))?(?:#.*)?$/i.exec(uri);
  if (!match) {
    throw new Error("MongoDB URI must use mongodb:// or mongodb+srv://.");
  }
  if (/\s/.test(uri)) {
    throw new Error("MongoDB URI must not contain unescaped whitespace.");
  }
  const protocol = `${match[1]!.toLowerCase()}:` as "mongodb:" | "mongodb+srv:";
  const authority = match[2] ?? "";
  const pathname = (match[3] ?? "").replace(/^\/+/, "");
  const atIndex = authority.lastIndexOf("@");
  const hostList = atIndex >= 0 ? authority.slice(atIndex + 1) : authority;
  if (!hostList) {
    throw new Error("MongoDB URI must include at least one host.");
  }
  const hosts = hostList.split(",").map((entry) => entry.trim());
  if (hosts.some((entry) => !entry)) {
    throw new Error("MongoDB URI contains an empty host entry.");
  }
  for (const entry of hosts) {
    if (entry.startsWith("[")) {
      const ipv6Match = /^\[[^\]]+\](?::(\d+))?$/.exec(entry);
      if (!ipv6Match) throw new Error("MongoDB URI contains an invalid IPv6 host.");
      if (ipv6Match[1] !== undefined) {
        const port = Number(ipv6Match[1]);
        if (!Number.isInteger(port) || port < 1 || port > 65535) {
          throw new Error("MongoDB URI contains an invalid port.");
        }
      }
      continue;
    }
    const colonIndex = entry.lastIndexOf(":");
    if (colonIndex >= 0) {
      const host = entry.slice(0, colonIndex);
      const portText = entry.slice(colonIndex + 1);
      const port = Number(portText);
      if (!host || !/^\d+$/.test(portText) || !Number.isInteger(port) || port < 1 || port > 65535) {
        throw new Error("MongoDB URI contains an invalid host or port.");
      }
    }
  }
  if (protocol === "mongodb+srv:" && hosts.length !== 1) {
    throw new Error("mongodb+srv:// URI must contain exactly one host.");
  }
  let database: string | undefined;
  if (pathname) {
    try {
      database = decodeURIComponent(pathname.split("/", 1)[0]!) || undefined;
    } catch {
      throw new Error("MongoDB connection URI is invalid.");
    }
  }
  return { protocol, hosts, hostList: hosts.join(","), database };
}

export function mongoConfigFromEnvironment(env: NodeJS.ProcessEnv = process.env): MongoConnectionConfig {
  const uri = (env.DBSTUDIO_MONGODB_URL || env.MONGODB_URI || "").trim();
  if (!uri) throw new Error("Configure MongoDB with DBSTUDIO_MONGODB_URL or MONGODB_URI.");
  const parsed = parseMongoUri(uri);
  const database = env.DBSTUDIO_MONGODB_DATABASE?.trim()
    || env.MONGODB_DATABASE?.trim()
    || parsed.database;
  const timeout = Number(env.MONGODB_CONNECT_TIMEOUT_MS ?? 10_000);
  if (!Number.isInteger(timeout) || timeout < 1 || timeout > 120_000) {
    throw new Error("MONGODB_CONNECT_TIMEOUT_MS must be between 1 and 120000.");
  }
  return { uri, database, connectTimeoutMS: timeout };
}

export class MongoDocumentAdapter {
  private readonly client: MongoClient;
  private connection?: Promise<MongoClient>;

  constructor(private readonly config: MongoConnectionConfig) {
    validateMongoUri(config.uri);
    this.client = new MongoClient(config.uri, {
      serverSelectionTimeoutMS: config.connectTimeoutMS ?? 10_000,
    });
  }

  async testConnection(): Promise<{ database: string; serverVersion: string }> {
    try {
      const client = await this.connect();
      const result = await client.db("admin").command({ buildInfo: 1 });
      return {
        database: this.config.database ?? "admin",
        serverVersion: String(result.version ?? "unknown"),
      };
    } catch (error) {
      const message = await diagnoseMongoConnectionError(error, this.config.uri, this.config.connectTimeoutMS ?? 10_000);
      throw new Error(message);
    }
  }

  async listDatabases(): Promise<string[]> {
    const client = await this.connect();
    const result = await client.db("admin").admin().listDatabases({ nameOnly: true });
    return result.databases.map((database) => database.name).sort((left, right) => left.localeCompare(right));
  }

  async listCollections(database = this.requireDatabase()): Promise<string[]> {
    const client = await this.connect();
    const collections = await client.db(database).listCollections({}, { nameOnly: true }).toArray();
    return collections.map((collection) => collection.name).sort((left, right) => left.localeCompare(right));
  }

  async listIndexes(database: string, collection: string): Promise<MongoIndexMetadata[]> {
    const indexes = await (await this.connect()).db(database).collection<Document>(collection).listIndexes().toArray();
    return indexes.map((index) => {
      const key = (index.key ?? {}) as Record<string, unknown>;
      const metadata: MongoIndexMetadata = {
        name: String(index.name ?? ""),
        key,
        unique: index.unique === true,
        sparse: index.sparse === true,
        twoDSphere: Object.values(key).some((value) => value === "2dsphere"),
      };
      if (typeof index.expireAfterSeconds === "number") metadata.expireAfterSeconds = index.expireAfterSeconds;
      if (typeof index.hidden === "boolean") metadata.hidden = index.hidden;
      if (isDocument(index.partialFilterExpression)) metadata.partialFilterExpression = index.partialFilterExpression;
      return metadata;
    });
  }

  async createTwoDSphereIndex(database: string, collection: string, field = "geometry"): Promise<string> {
    validateMongoFieldPath(field);
    return (await this.connect()).db(database).collection<Document>(collection).createIndex({ [field]: "2dsphere" });
  }

  async findDocuments(
    database: string,
    collection: string,
    options: MongoFindOptions = {},
  ): Promise<MongoDocument[]> {
    return (await this.findCursor(database, collection, options)).toArray() as Promise<MongoDocument[]>;
  }

  async findDocumentsPreview(database: string, collection: string, options: MongoFindOptions = {}): Promise<string> {
    const limit = options.limit ?? 100;
    if (!Number.isInteger(limit) || limit < 1 || limit > 1_000) {
      throw new Error("每页数量必须在 1 到 1000 之间。");
    }
    const cursor = await this.findCursor(database, collection, { ...options, limit });
    return serializeMongoPreview(cursor);
  }

  async *iterateDocuments(database: string, collection: string, options: MongoFindOptions): AsyncGenerator<MongoDocument> {
    const cursor = await this.findCursor(database, collection, options);
    try {
      yield* cursor;
    } finally {
      await cursor.close();
    }
  }

  private async findCursor(database: string, collection: string, options: MongoFindOptions) {
    const cursor = (await this.connect()).db(database).collection<Document>(collection).find(
      (options.filter ?? {}) as Document,
      { projection: options.projection as FindOptions["projection"] },
    );
    if (options.sort) cursor.sort(options.sort as Sort);
    if (options.skip !== undefined) cursor.skip(options.skip);
    if (options.limit !== undefined) cursor.limit(options.limit);
    return cursor;
  }

  async deleteDocument(database: string, collection: string, filterJson: string): Promise<number> {
    const filter = parseMongoEjson(filterJson, "MongoDB 删除条件") as Document;
    if (!filter || typeof filter !== "object" || Array.isArray(filter)) {
      throw new Error("MongoDB 删除条件必须是 JSON 对象。");
    }
    const result = await (await this.connect()).db(database).collection<Document>(collection).deleteOne(filter);
    return result.deletedCount;
  }

  async replaceDocument(database: string, collection: string, filterJson: string, replacementJson: string): Promise<number> {
    const filter = parseMongoEjson(filterJson, "MongoDB 替换条件") as Document;
    const replacement = parseMongoEjson(replacementJson, "MongoDB 文档") as Document;
    if (!filter || typeof filter !== "object" || Array.isArray(filter)) {
      throw new Error("MongoDB 替换条件必须是 JSON 对象。");
    }
    if (!replacement || typeof replacement !== "object" || Array.isArray(replacement)) {
      throw new Error("MongoDB 文档必须是 JSON 对象。");
    }
    const { _id: _ignored, ...body } = replacement;
    const result = await (await this.connect()).db(database).collection<Document>(collection).replaceOne(filter, body);
    return result.matchedCount;
  }

  async aggregateDocuments(
    database: string,
    collection: string,
    pipeline: MongoDocument[],
    limit = 100,
  ): Promise<MongoDocument[]> {
    return (await this.aggregateCursor(database, collection, pipeline, limit)).toArray() as Promise<MongoDocument[]>;
  }

  async aggregateDocumentsPreview(
    database: string, collection: string, pipeline: MongoDocument[], limit: number,
  ): Promise<string> {
    if (!Number.isInteger(limit) || limit < 1 || limit > 1_000) {
      throw new Error("每页数量必须在 1 到 1000 之间。");
    }
    const cursor = await this.aggregateCursor(database, collection, pipeline, limit);
    return serializeMongoPreview(cursor);
  }

  private async aggregateCursor(database: string, collection: string, pipeline: MongoDocument[], limit: number) {
    if (!Array.isArray(pipeline)) throw new Error("MongoDB aggregation pipeline must be an array.");
    const cursor = (await this.connect()).db(database).collection<Document>(collection).aggregate<Document>(pipeline as Document[]);
    if (limit > 0) cursor.limit(limit);
    return cursor;
  }

  async importDocuments(
    database: string,
    collection: string,
    documents: MongoDocument[],
  ): Promise<number> {
    if (!Array.isArray(documents) || documents.some((document) => !isDocument(document))) {
      throw new Error("MongoDB import data must be a document or an array of documents.");
    }
    if (documents.length === 0) return 0;
    const target = (await this.connect()).db(database).collection<Document>(collection);
    let insertedCount = 0;
    for (let offset = 0; offset < documents.length; offset += 1_000) {
      const result = await target.insertMany(documents.slice(offset, offset + 1_000), { ordered: true });
      insertedCount += result.insertedCount;
    }
    return insertedCount;
  }

  async importGeoJson(database: string, collection: string, content: string, geometryField = "geometry"): Promise<number> {
    const value = parseMongoEjson(content, "GeoJSON data");
    return this.importDocuments(database, collection, geoJsonToMongoDocuments(value, geometryField));
  }

  async exportDocuments(
    database: string,
    collection: string,
    options: MongoFindOptions = {},
  ): Promise<MongoDocument[]> {
    return this.findDocuments(database, collection, options);
  }

  async exportGeoJson(
    database: string,
    collection: string,
    options: MongoFindOptions = {},
    geometryField = "geometry",
  ): Promise<MongoDocument> {
    return mongoDocumentsToGeoJson(await this.exportDocuments(database, collection, options), geometryField);
  }

  async close(): Promise<void> {
    await this.client.close();
    this.connection = undefined;
  }

  private async connect(): Promise<MongoClient> {
    this.connection ??= this.client.connect();
    return this.connection;
  }

  private requireDatabase(): string {
    if (!this.config.database) throw new Error("Set DBSTUDIO_MONGODB_DATABASE or provide a database in the MongoDB URI.");
    return this.config.database;
  }
}

export function parseMongoJson(content: string): MongoDocument[] {
  const value = parseMongoEjson(content, "MongoDB JSON data");
  const documents = Array.isArray(value) ? value : [value];
  if (!documents.every(isDocument)) throw new Error("MongoDB JSON data must contain document objects.");
  return documents;
}

export function parseMongoEjson(content: string, label = "MongoDB JSON"): unknown {
  try {
    return EJSON.parse(content.replace(/^\uFEFF/, ""));
  } catch (error) {
    throw new Error(`Invalid ${label}: ${error instanceof Error ? error.message : "parse error"}`);
  }
}

async function serializeMongoPreview(
  cursor: AsyncIterable<Document> & { close(): Promise<void> },
): Promise<string> {
  const maxBytes = 2 * 1024 * 1024;
  const overflow = () => new Error("MongoDB 预览超过 2 MiB，请减少每页数量，或用 Projection、$project 排除大字段。");
  const parts: string[] = [];
  let bytes = 2;
  try {
    for await (const document of cursor) {
      // Avoid encoding very large single documents only to discard the result.
      if (BSON.calculateObjectSize(document) > 8 * 1024 * 1024) throw overflow();
      const json = stringifyMongoJson(document, false);
      bytes += Buffer.byteLength(json) + (parts.length ? 1 : 0);
      if (bytes > maxBytes) throw overflow();
      parts.push(json);
    }
    return `[${parts.join(",")}]`;
  } finally {
    await cursor.close();
  }
}

export function stringifyMongoJson(value: unknown, pretty = true): string {
  return EJSON.stringify(value, null, pretty ? 2 : 0, { relaxed: true });
}

function validateMongoUri(uri: string): void {
  if (!/^mongodb(?:\+srv)?:\/\//i.test(uri)) {
    throw new Error("MongoDB URI must use mongodb:// or mongodb+srv://.");
  }
  if (/\s/.test(uri)) throw new Error("MongoDB URI must not contain unescaped whitespace.");
}

function isDocument(value: unknown): value is MongoDocument {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isGeoJsonGeometry(value: unknown): value is MongoDocument {
  if (!isDocument(value) || typeof value.type !== "string") return false;
  if (value.type === "GeometryCollection") {
    return Array.isArray(value.geometries) && value.geometries.every(isGeoJsonGeometry);
  }
  return ["Point", "MultiPoint", "LineString", "MultiLineString", "Polygon", "MultiPolygon"].includes(value.type)
    && Array.isArray(value.coordinates);
}

function validateMongoFieldPath(field: string): void {
  if (!field || field.length > 255 || field.split(".").some((part) => !/^[A-Za-z_][A-Za-z0-9_]*$/.test(part))) {
    throw new Error("MongoDB field path must contain only letters, digits, underscores, and dot-separated names.");
  }
}

function readFieldPath(document: MongoDocument, field: string): unknown {
  return field.split(".").reduce<unknown>((value, part) => isDocument(value) ? value[part] : undefined, document);
}

function setFieldPath(document: MongoDocument, field: string, value: unknown): void {
  const parts = field.split(".");
  let current = document;
  for (const part of parts.slice(0, -1)) {
    const child = current[part];
    if (child === undefined) current[part] = {};
    else if (!isDocument(child)) throw new Error(`GeoJSON field path '${field}' conflicts with a non-object property.`);
    current = current[part] as MongoDocument;
  }
  current[parts.at(-1)!] = value;
}

function deleteFieldPath(document: MongoDocument, field: string): void {
  const parts = field.split(".");
  const parents: Array<{ document: MongoDocument; key: string }> = [];
  let current: MongoDocument = document;
  for (const part of parts.slice(0, -1)) {
    const child = current[part];
    if (!isDocument(child)) return;
    parents.push({ document: current, key: part });
    current = child;
  }
  const leaf = parts.at(-1);
  if (leaf) delete current[leaf];
  for (const parent of parents.reverse()) {
    if (Object.keys(parent.document[parent.key] as MongoDocument).length > 0) break;
    delete parent.document[parent.key];
  }
}

function geoJsonId(value: unknown): string | number {
  if (typeof value === "string" || typeof value === "number") return value;
  if (isDocument(value) && typeof value.toHexString === "function") return String(value.toHexString());
  return String(value);
}

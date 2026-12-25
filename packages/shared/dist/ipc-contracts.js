// Phase 2.2: shared IPC argument contracts. Both the preload boundary and the
// renderer import these schemas so a type change breaks compilation and an
// invalid runtime call is rejected with a structured error.
import { z } from "zod";
import { databaseEngines } from "./database-engines.js";
const identifier = z.string().min(1).max(256);
const optionalIdentifier = z.string().max(256).optional();
const boundedText = z.string().max(200_000);
const parameters = z.array(z.unknown()).max(2_000).optional();
const operationId = z.string().min(1).max(128).optional();
export const connectionProfileSchema = z.object({
    id: z.string().optional(),
    name: identifier,
    engine: z.enum(databaseEngines),
    host: z.string().max(512).optional(),
    port: z.number().int().min(1).max(65535).optional(),
    database: z.string().max(256).optional(),
    user: z.string().max(256).optional(),
    password: z.string().max(4096).optional(),
    uri: z.string().max(4096).optional(),
    path: z.string().max(2048).optional(),
    ssl: z.boolean().optional(),
    /**
     * TLS mode. Replaces the boolean `ssl` for new profiles; `ssl` is kept so
     * profiles saved before the TLS mode existed keep working.
     */
    tlsMode: z.enum(["disable", "require", "verify-ca", "verify-full"]).optional(),
    /** PEM encoded certificate authorities used by `verify-ca` / `verify-full`. */
    tlsCaCertificates: z.array(z.object({
        pem: z.string().max(64_000),
        label: z.string().max(256).optional(),
    }).strict()).max(8).optional(),
    /** Client certificate and its private key for mutual TLS. */
    tlsClientCertificate: z.object({
        cert: z.string().max(64_000),
        key: z.string().max(64_000),
        passphrase: z.string().max(4096).optional(),
    }).strict().optional(),
    encrypt: z.boolean().optional(),
    trustServerCertificate: z.boolean().optional(),
    ssh: z.object({
        enabled: z.boolean(),
        host: z.string().max(512).optional(),
        port: z.number().int().min(1).max(65535).optional(),
        username: z.string().max(256).optional(),
        authentication: z.enum(["password", "privateKey"]).optional(),
        hostFingerprint: z.string().max(512).optional(),
        password: z.string().max(4096).optional(),
        privateKey: z.string().max(1_000_000).optional(),
        passphrase: z.string().max(4096).optional(),
    }).optional(),
}).strict();
export const tableRowChangeSchema = z.object({
    primaryKeyValues: z.record(z.string(), z.unknown()),
    values: z.record(z.string(), z.unknown()),
}).strict();
export const columnMappingSchema = z.object({
    sourceColumn: identifier,
    targetColumn: identifier,
}).strict();
export const ipcArgSchemas = {
    "connections:save": z.tuple([connectionProfileSchema]),
    "connections:remove": z.tuple([identifier]),
    "connections:test": z.tuple([identifier]),
    "connections:test-draft": z.tuple([connectionProfileSchema.partial().extend({ name: z.string().optional() })]),
    "connections:list": z.tuple([]),
    "database:vector-search": z.tuple([identifier, z.object({
            schema: identifier, table: identifier, column: identifier, text: z.string().trim().min(1).max(8192),
            metric: z.enum(["cosine", "l2", "inner-product"]), topK: z.number().int().min(1).max(1000),
        }).strict(), operationId]),
    "database:query": z.tuple([identifier, boundedText, parameters, operationId,
        z.object({ preview: z.boolean().optional(), deferLargeCells: z.boolean().optional() }).strict().optional()]),
    "database:query:cached-result": z.tuple([identifier]),
    "database:query:cached-cell": z.tuple([identifier, z.number().int().min(0), identifier]),
    "database:query:export": z.tuple([identifier, boundedText, parameters, z.string().min(1).max(128)]),
    "database:query:export-geojson-temp": z.tuple([identifier, boundedText, parameters, optionalIdentifier, z.string().min(1).max(128).optional()]),
    "database:query:cancel": z.tuple([z.string().min(1).max(128)]),
    "database:tables": z.tuple([identifier, optionalIdentifier, z.object({ limit: z.number().int().min(0).max(10_000) }).optional()]),
    "database:functions": z.tuple([identifier, optionalIdentifier]),
    "database:columns": z.tuple([identifier, identifier, optionalIdentifier]),
    "database:foreign-keys": z.tuple([identifier, identifier, optionalIdentifier]),
    "database:table-indexes": z.tuple([identifier, identifier, optionalIdentifier]),
    "database:table-partitions": z.tuple([identifier, identifier, optionalIdentifier]),
    "database:update-rows": z.tuple([identifier, z.object({
            schema: identifier,
            table: identifier,
            changes: z.array(tableRowChangeSchema).max(100),
        }).strict()]),
    "database:transfer-table": z.tuple([identifier, z.object({
            targetConnectionId: identifier,
            sourceTable: identifier,
            sourceSchema: optionalIdentifier,
            targetTable: identifier,
            targetSchema: optionalIdentifier,
            pageSize: z.number().int().min(1).max(10_000).optional(),
            columnMappings: z.array(columnMappingSchema).max(1000).optional(),
        }).strict()]),
    "query-history:record": z.tuple([z.object({
            id: z.string().optional(),
            connectionId: z.string().optional(),
            connectionName: z.string().optional(),
            engine: z.string().optional(),
            sql: z.string(),
            executedAt: z.string().optional(),
            command: z.string().optional(),
            rowCount: z.number().optional(),
            durationMs: z.number().optional(),
            outcome: z.enum(["success", "error"]).optional(),
        }).passthrough()]),
    "query-history:clear": z.tuple([identifier.optional()]),
    "query-history:favorite:remove": z.tuple([identifier]),
    "ai:model:test": z.tuple([z.enum(["chat", "embedding", "rerank"]), z.record(z.string(), z.unknown())]),
    "ai:schema-index:build": z.tuple([identifier, identifier, z.array(identifier).max(1000), identifier]),
    "ai:schema-index:clear": z.tuple([identifier, identifier]),
    "ai:assistant:run": z.tuple([z.object({
            requestId: identifier,
            connectionId: identifier,
            modelId: optionalIdentifier,
            task: z.enum(["generate", "repair", "explain", "explain-plan", "optimize", "gis", "ask"]),
            request: z.string().max(20_000),
            schema: optionalIdentifier,
            schemas: z.array(identifier).max(32).optional(),
            selectedTables: z.array(identifier).max(1000).optional(),
            includeSchema: z.boolean(),
            refreshSchema: z.boolean().optional(),
            selectedSql: boundedText.optional(),
            executionPlan: boundedText.optional(),
            error: z.object({ code: z.string().optional(), message: z.string(), position: z.number().optional() }).optional(),
        }).strict()]),
    "mongo:find": z.tuple([identifier, identifier, identifier, z.record(z.string(), z.unknown()).optional()]),
    "mongo:aggregate": z.tuple([identifier, identifier, identifier, z.array(z.record(z.string(), z.unknown())).max(1000), z.number().int().min(1).max(1000)]),
    "mongo:delete-document": z.tuple([identifier, identifier, identifier, z.string().min(1).max(20_000)]),
    "mongo:replace-document": z.tuple([identifier, identifier, identifier, z.string().min(1).max(20_000), boundedText]),
    "bi:list": z.tuple([]),
    "bi:chart": z.tuple([identifier]),
    "bi:save": z.tuple([z.record(z.string(), z.unknown())]),
    "bi:remove": z.tuple([identifier]),
    "automation:list": z.tuple([]),
    "automation:save": z.tuple([z.record(z.string(), z.unknown())]),
    "automation:remove": z.tuple([identifier]),
    "automation:run": z.tuple([identifier]),
    "designer:preview": z.tuple([identifier, identifier, z.enum(["create", "alter"]), z.object({
            name: z.string().min(1).max(256),
            columns: z.array(z.object({ name: z.string().min(1).max(256), dataType: z.string().min(1).max(200), nullable: z.boolean(), defaultValue: z.string().max(500).nullable(), primaryKey: z.boolean() })).min(1).max(200),
            indexes: z.array(z.object({ name: z.string().min(1).max(256), columns: z.array(z.string().max(256)).min(1).max(32), unique: z.boolean() })).max(100),
            foreignKeys: z.array(z.object({ name: z.string().min(1).max(256), columns: z.array(z.string().max(256)).min(1).max(32), referencedSchema: z.string().max(256).optional(), referencedTable: z.string().min(1).max(256), referencedColumns: z.array(z.string().max(256)).min(1).max(32) })).max(100),
        })]),
    "designer:apply": z.tuple([identifier, z.array(z.object({ sql: z.string().min(1).max(100_000) })).max(500)]),
    "backup:create": z.tuple([identifier, identifier, z.object({ includeData: z.boolean().optional() }).optional()]),
    "backup:restore": z.tuple([identifier, z.string().min(1).max(50_000_000)]),
    "sync:preview": z.tuple([identifier, identifier, identifier, identifier, z.object({ includeDrops: z.boolean().optional() }).optional()]),
    "sync:data-preview": z.tuple([identifier, identifier, identifier, identifier, identifier, identifier, z.boolean().optional()]),
    "sync:data-run": z.tuple([identifier, identifier, identifier, identifier, identifier, identifier, z.enum(["append", "replace"]).optional(), z.number().int().min(1).max(1000).optional()]),
    "sync:apply": z.tuple([identifier, z.array(z.object({ sql: z.string().min(1).max(100_000) })).max(500)]),
    "gis:import": z.tuple([identifier, z.string().min(1).max(4096), identifier, z.record(z.string(), z.unknown()), identifier.optional()]),
    "gis:export": z.tuple([identifier, identifier, z.string().min(1).max(4096), z.record(z.string(), z.unknown()).optional(), identifier.optional()]),
    "gis-agent:runtime": z.tuple([]),
    "gis-agent:session:create": z.tuple([z.object({
            sessionId: optionalIdentifier,
            files: z.array(z.union([
                z.string().min(1).max(4096),
                z.object({ path: z.string().min(1).max(4096), layerName: optionalIdentifier }).strict(),
            ])).max(100).optional(),
            allowedOutputDir: z.string().min(1).max(4096).optional(),
            allowOverwrite: z.boolean().optional(),
            autoApproveTempSteps: z.boolean().optional(),
            authorizedConnections: z.record(z.string(), z.object({
                mode: z.enum(["read_only", "read_write"]),
                allowedSchemas: z.array(z.string().min(1).max(128)).max(100).optional(),
            }).strict()).optional(),
        }).strict()]),
    "gis-agent:session:add-files": z.tuple([identifier, z.array(z.union([
            z.string().min(1).max(4096),
            z.object({ path: z.string().min(1).max(4096), layerName: optionalIdentifier }).strict(),
        ])).max(100)]),
    "gis-agent:session:add-geojson": z.tuple([identifier, z.object({
            filename: z.string().min(1).max(256),
            content: z.string().min(2).max(40 * 1024 * 1024),
        }).strict()]),
    "gis-agent:session:add-postgis-table": z.tuple([identifier, z.object({
            connectionId: identifier,
            schema: optionalIdentifier,
            tableName: identifier,
        }).strict()]),
    "gis-agent:session:authorize-connection": z.tuple([identifier, z.object({
            connectionId: identifier,
            mode: z.enum(["read_only", "read_write"]),
            allowedSchemas: z.array(z.string().min(1).max(128)).max(100).optional(),
        }).strict()]),
    "gis-agent:session:revoke-connection": z.tuple([identifier, identifier]),
    "gis-agent:session:preview-layer": z.tuple([identifier, identifier, z.object({
            limit: z.number().int().min(1).max(2000).optional(),
            sourceEncoding: z.string().min(1).max(64).optional(),
        }).strict().optional()]),
    "gis-agent:session:export-layer": z.tuple([identifier, identifier]),
    "files:open-gis-files": z.tuple([]),
    "gis-agent:session:get": z.tuple([identifier]),
    "gis-agent:session:close": z.tuple([identifier]),
    "gis-agent:run:start": z.tuple([z.object({
            sessionId: identifier,
            prompt: z.string().min(1).max(20_000),
            modelId: optionalIdentifier,
            autoApproveTempSteps: z.boolean().optional(),
            autoApproveAllSteps: z.boolean().optional(),
        }).strict()]),
    "gis-agent:run:resolve-checkpoint": z.tuple([identifier, identifier, z.object({
            checkpointId: identifier,
            decision: z.enum(["approved", "modified", "rejected"]),
            modifiedArgs: z.record(z.string(), z.unknown()).optional(),
            optionId: identifier.optional(),
            reason: z.string().max(2_000).optional(),
        }).strict()]),
    "gis-agent:run:pause": z.tuple([identifier]),
    "gis-agent:run:steer": z.tuple([identifier, z.string().min(1).max(4_000)]),
    "gis-agent:run:abort": z.tuple([identifier, z.string().max(2_000).optional()]),
    "gis-agent:run:events": z.tuple([identifier]),
    "gis-agent:run:snapshot": z.tuple([identifier]),
    "gis-agent:run:export-log": z.tuple([identifier, z.enum(["json", "log"]).optional()]),
    "gis-agent:template:save": z.tuple([identifier, z.object({
            name: z.string().min(1).max(100),
            description: z.string().max(500).optional(),
            id: identifier.optional(),
        }).strict()]),
    "gis-agent:template:list": z.tuple([]),
    "gis-agent:template:get": z.tuple([identifier]),
    "gis-agent:template:delete": z.tuple([identifier]),
    "gis-agent:template:run": z.tuple([z.object({
            sessionId: identifier,
            templateId: identifier,
            inputHandles: z.record(identifier, identifier).optional(),
            autoApproveTempSteps: z.boolean().optional(),
            autoApproveAllSteps: z.boolean().optional(),
        }).strict()]),
};
export function validateIpcArgs(channel, args) {
    const schema = ipcArgSchemas[channel];
    const result = schema.safeParse(args);
    if (result.success)
        return undefined;
    return {
        channel,
        issues: result.error.issues.map((issue) => ({ path: issue.path.join("."), message: issue.message })),
    };
}
export function assertIpcArgs(channel, args) {
    const error = validateIpcArgs(channel, args);
    if (error) {
        const detail = error.issues.map((issue) => `${issue.path || "(root)"}: ${issue.message}`).join("; ");
        throw new Error(`Invalid IPC arguments for ${error.channel}: ${detail}`);
    }
}
//# sourceMappingURL=ipc-contracts.js.map
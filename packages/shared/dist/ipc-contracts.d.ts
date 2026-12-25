import { z } from "zod";
export declare const connectionProfileSchema: z.ZodObject<{
    id: z.ZodOptional<z.ZodString>;
    name: z.ZodString;
    engine: z.ZodEnum<{
        clickhouse: "clickhouse";
        dm8: "dm8";
        doris: "doris";
        duckdb: "duckdb";
        elasticsearch: "elasticsearch";
        greenplum: "greenplum";
        hive: "hive";
        kingbase: "kingbase";
        mariadb: "mariadb";
        milvus: "milvus";
        mongodb: "mongodb";
        mysql: "mysql";
        neo4j: "neo4j";
        oceanbase: "oceanbase";
        opengauss: "opengauss";
        oracle: "oracle";
        postgres: "postgres";
        qdrant: "qdrant";
        redis: "redis";
        sqlite: "sqlite";
        sqlserver: "sqlserver";
        starrocks: "starrocks";
        tdengine: "tdengine";
        tidb: "tidb";
        trino: "trino";
    }>;
    host: z.ZodOptional<z.ZodString>;
    port: z.ZodOptional<z.ZodNumber>;
    database: z.ZodOptional<z.ZodString>;
    user: z.ZodOptional<z.ZodString>;
    password: z.ZodOptional<z.ZodString>;
    uri: z.ZodOptional<z.ZodString>;
    path: z.ZodOptional<z.ZodString>;
    ssl: z.ZodOptional<z.ZodBoolean>;
    tlsMode: z.ZodOptional<z.ZodEnum<{
        disable: "disable";
        require: "require";
        "verify-ca": "verify-ca";
        "verify-full": "verify-full";
    }>>;
    tlsCaCertificates: z.ZodOptional<z.ZodArray<z.ZodObject<{
        pem: z.ZodString;
        label: z.ZodOptional<z.ZodString>;
    }, z.core.$strict>>>;
    tlsClientCertificate: z.ZodOptional<z.ZodObject<{
        cert: z.ZodString;
        key: z.ZodString;
        passphrase: z.ZodOptional<z.ZodString>;
    }, z.core.$strict>>;
    encrypt: z.ZodOptional<z.ZodBoolean>;
    trustServerCertificate: z.ZodOptional<z.ZodBoolean>;
    ssh: z.ZodOptional<z.ZodObject<{
        enabled: z.ZodBoolean;
        host: z.ZodOptional<z.ZodString>;
        port: z.ZodOptional<z.ZodNumber>;
        username: z.ZodOptional<z.ZodString>;
        authentication: z.ZodOptional<z.ZodEnum<{
            password: "password";
            privateKey: "privateKey";
        }>>;
        hostFingerprint: z.ZodOptional<z.ZodString>;
        password: z.ZodOptional<z.ZodString>;
        privateKey: z.ZodOptional<z.ZodString>;
        passphrase: z.ZodOptional<z.ZodString>;
    }, z.core.$strip>>;
}, z.core.$strict>;
export declare const tableRowChangeSchema: z.ZodObject<{
    primaryKeyValues: z.ZodRecord<z.ZodString, z.ZodUnknown>;
    values: z.ZodRecord<z.ZodString, z.ZodUnknown>;
}, z.core.$strict>;
export declare const columnMappingSchema: z.ZodObject<{
    sourceColumn: z.ZodString;
    targetColumn: z.ZodString;
}, z.core.$strict>;
export declare const ipcArgSchemas: {
    readonly "connections:save": z.ZodTuple<[z.ZodObject<{
        id: z.ZodOptional<z.ZodString>;
        name: z.ZodString;
        engine: z.ZodEnum<{
            clickhouse: "clickhouse";
            dm8: "dm8";
            doris: "doris";
            duckdb: "duckdb";
            elasticsearch: "elasticsearch";
            greenplum: "greenplum";
            hive: "hive";
            kingbase: "kingbase";
            mariadb: "mariadb";
            milvus: "milvus";
            mongodb: "mongodb";
            mysql: "mysql";
            neo4j: "neo4j";
            oceanbase: "oceanbase";
            opengauss: "opengauss";
            oracle: "oracle";
            postgres: "postgres";
            qdrant: "qdrant";
            redis: "redis";
            sqlite: "sqlite";
            sqlserver: "sqlserver";
            starrocks: "starrocks";
            tdengine: "tdengine";
            tidb: "tidb";
            trino: "trino";
        }>;
        host: z.ZodOptional<z.ZodString>;
        port: z.ZodOptional<z.ZodNumber>;
        database: z.ZodOptional<z.ZodString>;
        user: z.ZodOptional<z.ZodString>;
        password: z.ZodOptional<z.ZodString>;
        uri: z.ZodOptional<z.ZodString>;
        path: z.ZodOptional<z.ZodString>;
        ssl: z.ZodOptional<z.ZodBoolean>;
        tlsMode: z.ZodOptional<z.ZodEnum<{
            disable: "disable";
            require: "require";
            "verify-ca": "verify-ca";
            "verify-full": "verify-full";
        }>>;
        tlsCaCertificates: z.ZodOptional<z.ZodArray<z.ZodObject<{
            pem: z.ZodString;
            label: z.ZodOptional<z.ZodString>;
        }, z.core.$strict>>>;
        tlsClientCertificate: z.ZodOptional<z.ZodObject<{
            cert: z.ZodString;
            key: z.ZodString;
            passphrase: z.ZodOptional<z.ZodString>;
        }, z.core.$strict>>;
        encrypt: z.ZodOptional<z.ZodBoolean>;
        trustServerCertificate: z.ZodOptional<z.ZodBoolean>;
        ssh: z.ZodOptional<z.ZodObject<{
            enabled: z.ZodBoolean;
            host: z.ZodOptional<z.ZodString>;
            port: z.ZodOptional<z.ZodNumber>;
            username: z.ZodOptional<z.ZodString>;
            authentication: z.ZodOptional<z.ZodEnum<{
                password: "password";
                privateKey: "privateKey";
            }>>;
            hostFingerprint: z.ZodOptional<z.ZodString>;
            password: z.ZodOptional<z.ZodString>;
            privateKey: z.ZodOptional<z.ZodString>;
            passphrase: z.ZodOptional<z.ZodString>;
        }, z.core.$strip>>;
    }, z.core.$strict>], null>;
    readonly "connections:remove": z.ZodTuple<[z.ZodString], null>;
    readonly "connections:test": z.ZodTuple<[z.ZodString], null>;
    readonly "connections:test-draft": z.ZodTuple<[z.ZodObject<{
        id: z.ZodOptional<z.ZodOptional<z.ZodString>>;
        engine: z.ZodOptional<z.ZodEnum<{
            clickhouse: "clickhouse";
            dm8: "dm8";
            doris: "doris";
            duckdb: "duckdb";
            elasticsearch: "elasticsearch";
            greenplum: "greenplum";
            hive: "hive";
            kingbase: "kingbase";
            mariadb: "mariadb";
            milvus: "milvus";
            mongodb: "mongodb";
            mysql: "mysql";
            neo4j: "neo4j";
            oceanbase: "oceanbase";
            opengauss: "opengauss";
            oracle: "oracle";
            postgres: "postgres";
            qdrant: "qdrant";
            redis: "redis";
            sqlite: "sqlite";
            sqlserver: "sqlserver";
            starrocks: "starrocks";
            tdengine: "tdengine";
            tidb: "tidb";
            trino: "trino";
        }>>;
        host: z.ZodOptional<z.ZodOptional<z.ZodString>>;
        port: z.ZodOptional<z.ZodOptional<z.ZodNumber>>;
        database: z.ZodOptional<z.ZodOptional<z.ZodString>>;
        user: z.ZodOptional<z.ZodOptional<z.ZodString>>;
        password: z.ZodOptional<z.ZodOptional<z.ZodString>>;
        uri: z.ZodOptional<z.ZodOptional<z.ZodString>>;
        path: z.ZodOptional<z.ZodOptional<z.ZodString>>;
        ssl: z.ZodOptional<z.ZodOptional<z.ZodBoolean>>;
        tlsMode: z.ZodOptional<z.ZodOptional<z.ZodEnum<{
            disable: "disable";
            require: "require";
            "verify-ca": "verify-ca";
            "verify-full": "verify-full";
        }>>>;
        tlsCaCertificates: z.ZodOptional<z.ZodOptional<z.ZodArray<z.ZodObject<{
            pem: z.ZodString;
            label: z.ZodOptional<z.ZodString>;
        }, z.core.$strict>>>>;
        tlsClientCertificate: z.ZodOptional<z.ZodOptional<z.ZodObject<{
            cert: z.ZodString;
            key: z.ZodString;
            passphrase: z.ZodOptional<z.ZodString>;
        }, z.core.$strict>>>;
        encrypt: z.ZodOptional<z.ZodOptional<z.ZodBoolean>>;
        trustServerCertificate: z.ZodOptional<z.ZodOptional<z.ZodBoolean>>;
        ssh: z.ZodOptional<z.ZodOptional<z.ZodObject<{
            enabled: z.ZodBoolean;
            host: z.ZodOptional<z.ZodString>;
            port: z.ZodOptional<z.ZodNumber>;
            username: z.ZodOptional<z.ZodString>;
            authentication: z.ZodOptional<z.ZodEnum<{
                password: "password";
                privateKey: "privateKey";
            }>>;
            hostFingerprint: z.ZodOptional<z.ZodString>;
            password: z.ZodOptional<z.ZodString>;
            privateKey: z.ZodOptional<z.ZodString>;
            passphrase: z.ZodOptional<z.ZodString>;
        }, z.core.$strip>>>;
        name: z.ZodOptional<z.ZodString>;
    }, z.core.$strict>], null>;
    readonly "connections:list": z.ZodTuple<[], null>;
    readonly "database:vector-search": z.ZodTuple<[z.ZodString, z.ZodObject<{
        schema: z.ZodString;
        table: z.ZodString;
        column: z.ZodString;
        text: z.ZodString;
        metric: z.ZodEnum<{
            cosine: "cosine";
            "inner-product": "inner-product";
            l2: "l2";
        }>;
        topK: z.ZodNumber;
    }, z.core.$strict>, z.ZodOptional<z.ZodString>], null>;
    readonly "database:query": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodArray<z.ZodUnknown>>, z.ZodOptional<z.ZodString>, z.ZodOptional<z.ZodObject<{
        preview: z.ZodOptional<z.ZodBoolean>;
        deferLargeCells: z.ZodOptional<z.ZodBoolean>;
    }, z.core.$strict>>], null>;
    readonly "database:query:cached-result": z.ZodTuple<[z.ZodString], null>;
    readonly "database:query:cached-cell": z.ZodTuple<[z.ZodString, z.ZodNumber, z.ZodString], null>;
    readonly "database:query:export": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodArray<z.ZodUnknown>>, z.ZodString], null>;
    readonly "database:query:export-geojson-temp": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodArray<z.ZodUnknown>>, z.ZodOptional<z.ZodString>, z.ZodOptional<z.ZodString>], null>;
    readonly "database:query:cancel": z.ZodTuple<[z.ZodString], null>;
    readonly "database:tables": z.ZodTuple<[z.ZodString, z.ZodOptional<z.ZodString>, z.ZodOptional<z.ZodObject<{
        limit: z.ZodNumber;
    }, z.core.$strip>>], null>;
    readonly "database:functions": z.ZodTuple<[z.ZodString, z.ZodOptional<z.ZodString>], null>;
    readonly "database:columns": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodString>], null>;
    readonly "database:foreign-keys": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodString>], null>;
    readonly "database:table-indexes": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodString>], null>;
    readonly "database:table-partitions": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodString>], null>;
    readonly "database:update-rows": z.ZodTuple<[z.ZodString, z.ZodObject<{
        schema: z.ZodString;
        table: z.ZodString;
        changes: z.ZodArray<z.ZodObject<{
            primaryKeyValues: z.ZodRecord<z.ZodString, z.ZodUnknown>;
            values: z.ZodRecord<z.ZodString, z.ZodUnknown>;
        }, z.core.$strict>>;
    }, z.core.$strict>], null>;
    readonly "database:transfer-table": z.ZodTuple<[z.ZodString, z.ZodObject<{
        targetConnectionId: z.ZodString;
        sourceTable: z.ZodString;
        sourceSchema: z.ZodOptional<z.ZodString>;
        targetTable: z.ZodString;
        targetSchema: z.ZodOptional<z.ZodString>;
        pageSize: z.ZodOptional<z.ZodNumber>;
        columnMappings: z.ZodOptional<z.ZodArray<z.ZodObject<{
            sourceColumn: z.ZodString;
            targetColumn: z.ZodString;
        }, z.core.$strict>>>;
    }, z.core.$strict>], null>;
    readonly "query-history:record": z.ZodTuple<[z.ZodObject<{
        id: z.ZodOptional<z.ZodString>;
        connectionId: z.ZodOptional<z.ZodString>;
        connectionName: z.ZodOptional<z.ZodString>;
        engine: z.ZodOptional<z.ZodString>;
        sql: z.ZodString;
        executedAt: z.ZodOptional<z.ZodString>;
        command: z.ZodOptional<z.ZodString>;
        rowCount: z.ZodOptional<z.ZodNumber>;
        durationMs: z.ZodOptional<z.ZodNumber>;
        outcome: z.ZodOptional<z.ZodEnum<{
            error: "error";
            success: "success";
        }>>;
    }, z.core.$loose>], null>;
    readonly "query-history:clear": z.ZodTuple<[z.ZodOptional<z.ZodString>], null>;
    readonly "query-history:favorite:remove": z.ZodTuple<[z.ZodString], null>;
    readonly "ai:model:test": z.ZodTuple<[z.ZodEnum<{
        chat: "chat";
        embedding: "embedding";
        rerank: "rerank";
    }>, z.ZodRecord<z.ZodString, z.ZodUnknown>], null>;
    readonly "ai:schema-index:build": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodArray<z.ZodString>, z.ZodString], null>;
    readonly "ai:schema-index:clear": z.ZodTuple<[z.ZodString, z.ZodString], null>;
    readonly "ai:assistant:run": z.ZodTuple<[z.ZodObject<{
        requestId: z.ZodString;
        connectionId: z.ZodString;
        modelId: z.ZodOptional<z.ZodString>;
        task: z.ZodEnum<{
            ask: "ask";
            explain: "explain";
            "explain-plan": "explain-plan";
            generate: "generate";
            gis: "gis";
            optimize: "optimize";
            repair: "repair";
        }>;
        request: z.ZodString;
        schema: z.ZodOptional<z.ZodString>;
        schemas: z.ZodOptional<z.ZodArray<z.ZodString>>;
        selectedTables: z.ZodOptional<z.ZodArray<z.ZodString>>;
        includeSchema: z.ZodBoolean;
        refreshSchema: z.ZodOptional<z.ZodBoolean>;
        selectedSql: z.ZodOptional<z.ZodString>;
        executionPlan: z.ZodOptional<z.ZodString>;
        error: z.ZodOptional<z.ZodObject<{
            code: z.ZodOptional<z.ZodString>;
            message: z.ZodString;
            position: z.ZodOptional<z.ZodNumber>;
        }, z.core.$strip>>;
    }, z.core.$strict>], null>;
    readonly "mongo:find": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodUnknown>>], null>;
    readonly "mongo:aggregate": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodArray<z.ZodRecord<z.ZodString, z.ZodUnknown>>, z.ZodNumber], null>;
    readonly "mongo:delete-document": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodString], null>;
    readonly "mongo:replace-document": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodString, z.ZodString], null>;
    readonly "bi:list": z.ZodTuple<[], null>;
    readonly "bi:chart": z.ZodTuple<[z.ZodString], null>;
    readonly "bi:save": z.ZodTuple<[z.ZodRecord<z.ZodString, z.ZodUnknown>], null>;
    readonly "bi:remove": z.ZodTuple<[z.ZodString], null>;
    readonly "automation:list": z.ZodTuple<[], null>;
    readonly "automation:save": z.ZodTuple<[z.ZodRecord<z.ZodString, z.ZodUnknown>], null>;
    readonly "automation:remove": z.ZodTuple<[z.ZodString], null>;
    readonly "automation:run": z.ZodTuple<[z.ZodString], null>;
    readonly "designer:preview": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodEnum<{
        alter: "alter";
        create: "create";
    }>, z.ZodObject<{
        name: z.ZodString;
        columns: z.ZodArray<z.ZodObject<{
            name: z.ZodString;
            dataType: z.ZodString;
            nullable: z.ZodBoolean;
            defaultValue: z.ZodNullable<z.ZodString>;
            primaryKey: z.ZodBoolean;
        }, z.core.$strip>>;
        indexes: z.ZodArray<z.ZodObject<{
            name: z.ZodString;
            columns: z.ZodArray<z.ZodString>;
            unique: z.ZodBoolean;
        }, z.core.$strip>>;
        foreignKeys: z.ZodArray<z.ZodObject<{
            name: z.ZodString;
            columns: z.ZodArray<z.ZodString>;
            referencedSchema: z.ZodOptional<z.ZodString>;
            referencedTable: z.ZodString;
            referencedColumns: z.ZodArray<z.ZodString>;
        }, z.core.$strip>>;
    }, z.core.$strip>], null>;
    readonly "designer:apply": z.ZodTuple<[z.ZodString, z.ZodArray<z.ZodObject<{
        sql: z.ZodString;
    }, z.core.$strip>>], null>;
    readonly "backup:create": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodObject<{
        includeData: z.ZodOptional<z.ZodBoolean>;
    }, z.core.$strip>>], null>;
    readonly "backup:restore": z.ZodTuple<[z.ZodString, z.ZodString], null>;
    readonly "sync:preview": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodString, z.ZodOptional<z.ZodObject<{
        includeDrops: z.ZodOptional<z.ZodBoolean>;
    }, z.core.$strip>>], null>;
    readonly "sync:data-preview": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodString, z.ZodString, z.ZodString, z.ZodOptional<z.ZodBoolean>], null>;
    readonly "sync:data-run": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodString, z.ZodString, z.ZodString, z.ZodOptional<z.ZodEnum<{
        append: "append";
        replace: "replace";
    }>>, z.ZodOptional<z.ZodNumber>], null>;
    readonly "sync:apply": z.ZodTuple<[z.ZodString, z.ZodArray<z.ZodObject<{
        sql: z.ZodString;
    }, z.core.$strip>>], null>;
    readonly "gis:import": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodRecord<z.ZodString, z.ZodUnknown>, z.ZodOptional<z.ZodString>], null>;
    readonly "gis:export": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodString, z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodUnknown>>, z.ZodOptional<z.ZodString>], null>;
    readonly "gis-agent:runtime": z.ZodTuple<[], null>;
    readonly "gis-agent:session:create": z.ZodTuple<[z.ZodObject<{
        sessionId: z.ZodOptional<z.ZodString>;
        files: z.ZodOptional<z.ZodArray<z.ZodUnion<readonly [z.ZodString, z.ZodObject<{
            path: z.ZodString;
            layerName: z.ZodOptional<z.ZodString>;
        }, z.core.$strict>]>>>;
        allowedOutputDir: z.ZodOptional<z.ZodString>;
        allowOverwrite: z.ZodOptional<z.ZodBoolean>;
        autoApproveTempSteps: z.ZodOptional<z.ZodBoolean>;
        authorizedConnections: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodObject<{
            mode: z.ZodEnum<{
                read_only: "read_only";
                read_write: "read_write";
            }>;
            allowedSchemas: z.ZodOptional<z.ZodArray<z.ZodString>>;
        }, z.core.$strict>>>;
    }, z.core.$strict>], null>;
    readonly "gis-agent:session:add-files": z.ZodTuple<[z.ZodString, z.ZodArray<z.ZodUnion<readonly [z.ZodString, z.ZodObject<{
        path: z.ZodString;
        layerName: z.ZodOptional<z.ZodString>;
    }, z.core.$strict>]>>], null>;
    readonly "gis-agent:session:add-geojson": z.ZodTuple<[z.ZodString, z.ZodObject<{
        filename: z.ZodString;
        content: z.ZodString;
    }, z.core.$strict>], null>;
    readonly "gis-agent:session:add-postgis-table": z.ZodTuple<[z.ZodString, z.ZodObject<{
        connectionId: z.ZodString;
        schema: z.ZodOptional<z.ZodString>;
        tableName: z.ZodString;
    }, z.core.$strict>], null>;
    readonly "gis-agent:session:authorize-connection": z.ZodTuple<[z.ZodString, z.ZodObject<{
        connectionId: z.ZodString;
        mode: z.ZodEnum<{
            read_only: "read_only";
            read_write: "read_write";
        }>;
        allowedSchemas: z.ZodOptional<z.ZodArray<z.ZodString>>;
    }, z.core.$strict>], null>;
    readonly "gis-agent:session:revoke-connection": z.ZodTuple<[z.ZodString, z.ZodString], null>;
    readonly "gis-agent:session:preview-layer": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodOptional<z.ZodObject<{
        limit: z.ZodOptional<z.ZodNumber>;
        sourceEncoding: z.ZodOptional<z.ZodString>;
    }, z.core.$strict>>], null>;
    readonly "gis-agent:session:export-layer": z.ZodTuple<[z.ZodString, z.ZodString], null>;
    readonly "files:open-gis-files": z.ZodTuple<[], null>;
    readonly "gis-agent:session:get": z.ZodTuple<[z.ZodString], null>;
    readonly "gis-agent:session:close": z.ZodTuple<[z.ZodString], null>;
    readonly "gis-agent:run:start": z.ZodTuple<[z.ZodObject<{
        sessionId: z.ZodString;
        prompt: z.ZodString;
        modelId: z.ZodOptional<z.ZodString>;
        autoApproveTempSteps: z.ZodOptional<z.ZodBoolean>;
        autoApproveAllSteps: z.ZodOptional<z.ZodBoolean>;
    }, z.core.$strict>], null>;
    readonly "gis-agent:run:resolve-checkpoint": z.ZodTuple<[z.ZodString, z.ZodString, z.ZodObject<{
        checkpointId: z.ZodString;
        decision: z.ZodEnum<{
            approved: "approved";
            modified: "modified";
            rejected: "rejected";
        }>;
        modifiedArgs: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodUnknown>>;
        optionId: z.ZodOptional<z.ZodString>;
        reason: z.ZodOptional<z.ZodString>;
    }, z.core.$strict>], null>;
    readonly "gis-agent:run:pause": z.ZodTuple<[z.ZodString], null>;
    readonly "gis-agent:run:steer": z.ZodTuple<[z.ZodString, z.ZodString], null>;
    readonly "gis-agent:run:abort": z.ZodTuple<[z.ZodString, z.ZodOptional<z.ZodString>], null>;
    readonly "gis-agent:run:events": z.ZodTuple<[z.ZodString], null>;
    readonly "gis-agent:run:snapshot": z.ZodTuple<[z.ZodString], null>;
    readonly "gis-agent:run:export-log": z.ZodTuple<[z.ZodString, z.ZodOptional<z.ZodEnum<{
        json: "json";
        log: "log";
    }>>], null>;
    readonly "gis-agent:template:save": z.ZodTuple<[z.ZodString, z.ZodObject<{
        name: z.ZodString;
        description: z.ZodOptional<z.ZodString>;
        id: z.ZodOptional<z.ZodString>;
    }, z.core.$strict>], null>;
    readonly "gis-agent:template:list": z.ZodTuple<[], null>;
    readonly "gis-agent:template:get": z.ZodTuple<[z.ZodString], null>;
    readonly "gis-agent:template:delete": z.ZodTuple<[z.ZodString], null>;
    readonly "gis-agent:template:run": z.ZodTuple<[z.ZodObject<{
        sessionId: z.ZodString;
        templateId: z.ZodString;
        inputHandles: z.ZodOptional<z.ZodRecord<z.ZodString, z.ZodString>>;
        autoApproveTempSteps: z.ZodOptional<z.ZodBoolean>;
        autoApproveAllSteps: z.ZodOptional<z.ZodBoolean>;
    }, z.core.$strict>], null>;
};
export type IpcChannel = keyof typeof ipcArgSchemas;
export interface IpcValidationError {
    channel: string;
    issues: Array<{
        path: string;
        message: string;
    }>;
}
export declare function validateIpcArgs(channel: IpcChannel, args: unknown[]): IpcValidationError | undefined;
export declare function assertIpcArgs(channel: IpcChannel, args: unknown[]): void;
//# sourceMappingURL=ipc-contracts.d.ts.map
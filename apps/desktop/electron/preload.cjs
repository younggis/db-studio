const { contextBridge, ipcRenderer, webUtils } = require("electron");
const { createGisExportBridge } = require("./gis-export-bridge.cjs");
const { createAiCancellationBridge } = require("./ai-cancellation-bridge.cjs");
const gisExportBridge = createGisExportBridge(ipcRenderer);
const aiCancellationBridge = createAiCancellationBridge(ipcRenderer);
const { validateIpcArgs } = require("@db-studio/shared/ipc-contracts");

// Validate renderer-supplied arguments at the preload boundary. Invalid calls
// reject with a structured error before crossing into the main process.
function invoke(channel, ...args) {
  const error = validateIpcArgs(channel, args);
  if (error) {
    const detail = error.issues.map((issue) => (issue.path || "(root)") + ": " + issue.message).join("; ");
    throw new Error("Invalid IPC arguments for " + channel + ": " + detail);
  }
  return ipcRenderer.invoke(channel, ...args);
}

contextBridge.exposeInMainWorld("dbStudio", {
  windowMenu: process.platform === "win32" ? {
    popup: (label, x, y) => ipcRenderer.invoke("window:popup-menu", label, x, y),
    setDark: (dark) => ipcRenderer.invoke("window:set-dark-title-bar", dark),
  } : undefined,
  queryHistory: {
    list: () => ipcRenderer.invoke("query-history:list"),
    record: (entry) => invoke("query-history:record", entry),
    clear: (connectionId) => invoke("query-history:clear", connectionId),
    saveFavorite: (favorite) => ipcRenderer.invoke("query-history:favorite:save", favorite),
    removeFavorite: (id) => invoke("query-history:favorite:remove", id),
    setRetention: (retention) => ipcRenderer.invoke("query-history:set-retention", retention),
  },
  ai: {
    settings: () => ipcRenderer.invoke("ai:settings:get"),
    saveSettings: (settings) => ipcRenderer.invoke("ai:settings:save", settings),
    testModel: (kind, profile) => invoke("ai:model:test", kind, profile),
    buildSchemaIndex: (connectionId, schema, selectedTables, requestId) => ipcRenderer.invoke("ai:schema-index:build", { connectionId, schema, selectedTables, requestId }),
    clearSchemaIndex: (connectionId, schema) => ipcRenderer.invoke("ai:schema-index:clear", { connectionId, schema }),
    run: (request) => invoke("ai:assistant:run", request),
    runMongo: (request) => ipcRenderer.invoke("ai:mongo-assistant:run", request),
    cancel: aiCancellationBridge.cancel,
    onDelta: (listener) => {
      const handler = (_event, payload) => listener(payload);
      ipcRenderer.on("ai:assistant:delta", handler);
      return () => ipcRenderer.removeListener("ai:assistant:delta", handler);
    },
  },
  connections: {
    list: () => ipcRenderer.invoke("connections:list"),
    backupAndResetUnreadable: () => ipcRenderer.invoke("connections:backup-and-reset-unreadable"),
    save: (connection) => invoke("connections:save", connection),
    duplicate: (id) => ipcRenderer.invoke("connections:duplicate", id),
    remove: (id) => invoke("connections:remove", id),
    test: (id) => invoke("connections:test", id),
    testDraft: (draft) => invoke("connections:test-draft", draft),
  },
  database: {
    databases: (id) => ipcRenderer.invoke("database:databases", id),
    openScope: (id, database) => ipcRenderer.invoke("database:open-scope", id, database),
    schemas: (id) => ipcRenderer.invoke("database:schemas", id),
    tables: (id, schema, options) => invoke("database:tables", id, schema, options),
    functions: (id, schema) => invoke("database:functions", id, schema),
    columns: (id, table, schema) => invoke("database:columns", id, table, schema),
    foreignKeys: (id, table, schema) => invoke("database:foreign-keys", id, table, schema),
    indexes: (id, table, schema) => invoke("database:table-indexes", id, table, schema),
    partitions: (id, table, schema) => invoke("database:table-partitions", id, table, schema),
    query: (id, sql, parameters, operationId) => invoke("database:query", id, sql, parameters, operationId),
    cancelQuery: (operationId) => invoke("database:query:cancel", operationId),
    updateRows: (id, input) => invoke("database:update-rows", id, input),
    exportTable: (id, table, schema) => ipcRenderer.invoke("database:export-table", id, table, schema),
    importTable: (id, table, schema) => ipcRenderer.invoke("database:import-table", id, table, schema),
    importTableToNewTable: (id, table, schema) => ipcRenderer.invoke("database:import-table-new", id, table, schema),
    transferTable: (id, input) => invoke("database:transfer-table", id, input),
  },
  mongo: {
    databases: (id) => ipcRenderer.invoke("mongo:databases", id),
    collections: (id, database) => ipcRenderer.invoke("mongo:collections", id, database),
    indexes: (id, database, collection) => ipcRenderer.invoke("mongo:indexes", id, database, collection),
    createTwoDSphereIndex: (id, database, collection, field) => ipcRenderer.invoke("mongo:create-2dsphere-index", id, database, collection, field),
    find: (id, database, collection, options) => invoke("mongo:find", id, database, collection, options),
    deleteDocument: (id, database, collection, filterJson) => invoke("mongo:delete-document", id, database, collection, filterJson),
    replaceDocument: (id, database, collection, filterJson, replacementJson) => invoke("mongo:replace-document", id, database, collection, filterJson, replacementJson),
    aggregate: (id, database, collection, pipeline, limit) => invoke("mongo:aggregate", id, database, collection, pipeline, limit),
    import: (id, database, collection) => ipcRenderer.invoke("mongo:import", id, database, collection),
    export: (id, database, collection, filter) => ipcRenderer.invoke("mongo:export", id, database, collection, filter),
    importGeoJson: (id, database, collection, geometryField) => ipcRenderer.invoke("mongo:geo-import", id, database, collection, geometryField),
    exportGeoJson: (id, database, collection, geometryField, filter) => ipcRenderer.invoke("mongo:geo-export", id, database, collection, geometryField, filter),
  },
  bi: {
    list: () => ipcRenderer.invoke("bi:list"),
    save: (input) => invoke("bi:save", input),
    remove: (id) => invoke("bi:remove", id),
  },
  automation: {
    list: () => ipcRenderer.invoke("automation:list"),
    save: (input) => invoke("automation:save", input),
    remove: (id) => invoke("automation:remove", id),
    run: (id) => invoke("automation:run", id),
  },
  designer: {
    preview: (connectionId, schema, mode, table) => invoke("designer:preview", connectionId, schema, mode, table),
    apply: (connectionId, statements) => invoke("designer:apply", connectionId, statements),
  },
  backup: {
    create: (connectionId, schema, options) => invoke("backup:create", connectionId, schema, options),
    restore: (connectionId, sql) => invoke("backup:restore", connectionId, sql),
  },
  sync: {
    preview: (sourceId, sourceSchema, targetId, targetSchema, options) => invoke("sync:preview", sourceId, sourceSchema, targetId, targetSchema, options),
    apply: (targetId, statements) => invoke("sync:apply", targetId, statements),
    dataPreview: (sourceId, sourceSchema, sourceTable, targetId, targetSchema, targetTable) => invoke("sync:data-preview", sourceId, sourceSchema, sourceTable, targetId, targetSchema, targetTable),
    dataRun: (sourceId, sourceSchema, sourceTable, targetId, targetSchema, targetTable, mode, pageSize) => invoke("sync:data-run", sourceId, sourceSchema, sourceTable, targetId, targetSchema, targetTable, mode, pageSize),
  },
  gis: {
    inspect: (file, options) => ipcRenderer.invoke("gis:inspect", file, options),
    preview: (file, options) => ipcRenderer.invoke("gis:preview", file, options),
    validate: (file, options) => ipcRenderer.invoke("gis:validate", file, options),
    inspectTable: (id, table) => ipcRenderer.invoke("gis:inspect-table", id, table),
    import: (id, file, table, options, operationId) => invoke("gis:import", id, file, table, options, operationId),
    export: gisExportBridge.export,
    cancel: (operationId) => ipcRenderer.send("gis:cancel", operationId),
    onProgress: (listener) => {
      const handler = (_event, progress) => listener(progress);
      ipcRenderer.on("gis:progress", handler);
      return () => ipcRenderer.removeListener("gis:progress", handler);
    },
  },
  files: {
    pathForFile: (file) => webUtils?.getPathForFile ? webUtils.getPathForFile(file) : file instanceof File ? (file.path ?? "") : "",
    rememberPath: (filePath) => ipcRenderer.invoke("files:remember-path", filePath),
    openSql: () => ipcRenderer.invoke("files:open-sql"),
    saveSql: (initial, text) => ipcRenderer.invoke("files:save-sql", initial, text),
    saveResult: (format, content) => ipcRenderer.invoke("files:save-result", format, content),
    openVector: () => ipcRenderer.invoke("files:open-vector"),
    openVectorDirectory: () => ipcRenderer.invoke("files:open-vector-directory"),
    saveVector: () => ipcRenderer.invoke("files:save-vector"),
  },
});

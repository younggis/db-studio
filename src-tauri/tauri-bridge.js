// Compatibility bridge for the Tauri shell, injected before the page loads.
//
// The renderer was written against the Electron preload bridge and calls
// `window.dbStudio.<namespace>.<method>(...)`. In the Tauri shell the same
// calls are forwarded to the Rust shell, which forwards them to the Node
// sidecar over a pipe.
//
// The channel names match the Electron preload exactly, so the renderer
// needs no change: `window.dbStudio` is reconstructed here from the same
// channel list the preload uses.
//
// This is a plain script, not a module: the Tauri init script runs before
// the page's own bundles, so it cannot rely on the bundler.

(function installTauriBridge() {
  if (window.dbStudio) return;

  // Tauri 2's JavaScript API lives in the `@tauri-apps/api` package, which
  // the renderer does not depend on: the workbench is an existing Electron
  // application and pulling the package in only for its `invoke` wrapper
  // would add a build dependency for four lines of code.
  //
  // The Rust shell injects `window.__TAURI_INTERNALS__.postMessage`, which
  // is the whole transport: it posts to the IPC endpoint and calls the
  // callback the shell registered. What follows is the promise wrapper
  // around it, with the same semantics as the package's `invoke`.
  var callbacks = Object.create(null);
  var callbackCounter = 0;

  function registerCallback(callback, once) {
    var identifier = "db-studio-callback-" + (callbackCounter++);
    callbacks[identifier] = function (data) {
      if (once) delete callbacks[identifier];
      return callback && callback(data);
    };
    return identifier;
  }

  function runCallback(identifier, data) {
    var handler = callbacks[identifier];
    if (!handler) return;
    delete callbacks[identifier];
    handler(data);
  }

  function tauriInvoke(command, payload, options) {
    var internals = window.__TAURI_INTERNALS__;
    if (!internals) {
      return Promise.reject(new Error("Tauri runtime unavailable; cannot reach the service process."));
    }
    // The shell injects the whole IPC stack: `invoke` is the promise
    // wrapper, `postMessage` the transport. Prefer `invoke` and fall back
    // to the wrapper below when it is absent.
    if (typeof internals.invoke === "function") {
      return internals.invoke(command, payload, options);
    }
    if (typeof internals.postMessage !== "function") {
      return Promise.reject(new Error("Tauri runtime unavailable; cannot reach the service process."));
    }
    internals.runCallback = runCallback;
    return new Promise(function (resolve, reject) {
      var callback = registerCallback(function (result) {
        resolve(result);
      }, true);
      var error = registerCallback(function (reason) {
        reject(reason);
      }, true);
      internals.postMessage({
        cmd: command,
        callback: callback,
        error: error,
        payload: payload,
        options: options
      });
    });
  }

  function forward(channel, args) {
    return tauriInvoke("invoke_ipc", { channel: channel, args: args });
  }

  function namespace(methods) {
    var built = {};
    Object.keys(methods).forEach(function (name) {
      built[name] = function () {
        return forward(methods[name], Array.prototype.slice.call(arguments));
      };
    });
    return built;
  }

  window.dbStudio = {
    windowMenu: {
      popup: function (label, x, y) { return forward("window:popup-menu", [label, x, y]); },
      setDark: function (dark) { return forward("window:set-dark-title-bar", [dark]); },
    },
    queryHistory: {
      list: function () { return forward("query-history:list", []); },
      record: function (entry) { return forward("query-history:record", [entry]); },
      clear: function (connectionId) { return forward("query-history:clear", [connectionId]); },
      saveFavorite: function (favorite) { return forward("query-history:favorite:save", [favorite]); },
      removeFavorite: function (id) { return forward("query-history:favorite:remove", [id]); },
      setRetention: function (retention) { return forward("query-history:set-retention", [retention]); },
    },
    ai: {
      settings: function () { return forward("ai:settings:get", []); },
      saveSettings: function (settings) { return forward("ai:settings:save", [settings]); },
      testModel: function (kind, profile) { return forward("ai:model:test", [kind, profile]); },
      buildSchemaIndex: function (connectionId, schema, selectedTables, requestId) {
        return forward("ai:schema-index:build", [{ connectionId: connectionId, schema: schema, selectedTables: selectedTables, requestId: requestId }]);
      },
      clearSchemaIndex: function (connectionId, schema) {
        return forward("ai:schema-index:clear", [{ connectionId: connectionId, schema: schema }]);
      },
      run: function (request) { return forward("ai:assistant:run", [request]); },
      runMongo: function (request) { return forward("ai:mongo-assistant:run", [request]); },
      onDelta: function (listener) {
        var handler = function (event) { listener(event.detail); };
        window.addEventListener("db-studio:ai-delta", handler);
        return function () { window.removeEventListener("db-studio:ai-delta", handler); };
      },
    },
    connections: {
      list: function () { return forward("connections:list", []); },
      backupAndResetUnreadable: function () { return forward("connections:backup-and-reset-unreadable", []); },
      save: function (connection) { return forward("connections:save", [connection]); },
      duplicate: function (id) { return forward("connections:duplicate", [id]); },
      remove: function (id) { return forward("connections:remove", [id]); },
      test: function (id) { return forward("connections:test", [id]); },
      testDraft: function (draft) { return forward("connections:test-draft", [draft]); },
    },
    database: namespace({
      databases: "database:databases",
      openScope: "database:open-scope",
      schemas: "database:schemas",
      tables: "database:tables",
      functions: "database:functions",
      columns: "database:columns",
      foreignKeys: "database:foreign-keys",
      indexes: "database:table-indexes",
      partitions: "database:table-partitions",
      query: "database:query",
      cancelQuery: "database:query:cancel",
      updateRows: "database:update-rows",
      exportTable: "database:export-table",
      importTable: "database:import-table",
      importTableToNewTable: "database:import-table-new",
      transferTable: "database:transfer-table",
    }),
    mongo: namespace({
      databases: "mongo:databases",
      collections: "mongo:collections",
      indexes: "mongo:indexes",
      createTwoDSphereIndex: "mongo:create-2dsphere-index",
      find: "mongo:find",
      deleteDocument: "mongo:delete-document",
      replaceDocument: "mongo:replace-document",
      aggregate: "mongo:aggregate",
      import: "mongo:import",
      export: "mongo:export",
      importGeoJson: "mongo:geo-import",
      exportGeoJson: "mongo:geo-export",
    }),
    bi: namespace({
      list: "bi:list",
      save: "bi:save",
      remove: "bi:remove",
    }),
    automation: namespace({
      list: "automation:list",
      save: "automation:save",
      remove: "automation:remove",
      run: "automation:run",
    }),
    designer: namespace({
      preview: "designer:preview",
      apply: "designer:apply",
    }),
    backup: namespace({
      create: "backup:create",
      restore: "backup:restore",
    }),
    sync: namespace({
      preview: "sync:preview",
      apply: "sync:apply",
      dataPreview: "sync:data-preview",
      dataRun: "sync:data-run",
    }),
    gis: namespace({
      inspect: "gis:inspect",
      preview: "gis:preview",
      validate: "gis:validate",
      inspectTable: "gis:inspect-table",
      import: "gis:import",
      cancel: "gis:cancel",
    }),
    files: namespace({
      rememberPath: "files:remember-path",
      openSql: "files:open-sql",
      saveSql: "files:save-sql",
      saveResult: "files:save-result",
      openVector: "files:open-vector",
      openVectorDirectory: "files:open-vector-directory",
      saveVector: "files:save-vector",
      pathForFile: "files:path-for-file",
    }),
  };
})();

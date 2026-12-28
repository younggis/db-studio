// The Windows Server 2012 R2 channel pins WebView2 109 (Chromium 109). A few
// ES2023/ES2024 helpers arrived in later Chromium versions and the bundled
// renderer dependencies use them; install them before any page code runs.
(function installPolyfills() {
  if (typeof Promise.withResolvers !== "function") {
    Promise.withResolvers = function withResolvers() {
      var resolve;
      var reject;
      var promise = new Promise(function (res, rej) {
        resolve = res;
        reject = rej;
      });
      return { promise: promise, resolve: resolve, reject: reject };
    };
  }
  if (typeof Array.prototype.toSorted !== "function") {
    Object.defineProperty(Array.prototype, "toSorted", {
      configurable: true,
      writable: true,
      value: function toSorted(compare) {
        return Array.prototype.slice.call(this).sort(compare);
      },
    });
  }
  if (typeof Array.prototype.toReversed !== "function") {
    Object.defineProperty(Array.prototype, "toReversed", {
      configurable: true,
      writable: true,
      value: function toReversed() {
        return Array.prototype.slice.call(this).reverse();
      },
    });
  }
  if (typeof Array.prototype.with !== "function") {
    Object.defineProperty(Array.prototype, "with", {
      configurable: true,
      writable: true,
      value: function withAt(index, value) {
        var copy = Array.prototype.slice.call(this);
        var target = index < 0 ? copy.length + index : index;
        copy[target] = value;
        return copy;
      },
    });
  }
  if (typeof Object.groupBy !== "function") {
    Object.groupBy = function groupBy(items, key) {
      var result = Object.create(null);
      var index = 0;
      for (var item of items) {
        var group = String(key(item, index++));
        (result[group] || (result[group] = [])).push(item);
      }
      return result;
    };
  }
  if (typeof Map.groupBy !== "function") {
    Map.groupBy = function mapGroupBy(items, key) {
      var result = new Map();
      var index = 0;
      for (var item of items) {
        var group = key(item, index++);
        var bucket = result.get(group);
        if (!bucket) result.set(group, (bucket = []));
        bucket.push(item);
      }
      return result;
    };
  }
  if (typeof String.prototype.isWellFormed !== "function") {
    String.prototype.isWellFormed = function isWellFormed() {
      try {
        encodeURIComponent(this);
        return true;
      } catch {
        return false;
      }
    };
  }
  if (typeof String.prototype.toWellFormed !== "function") {
    String.prototype.toWellFormed = function toWellFormed() {
      return String(this).replace(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(^|[^\uD800-\uDBFF])[\uDC00-\uDFFF]/g, function (match, prefix) {
        return (prefix || "") + "\uFFFD";
      });
    };
  }
  if (typeof Set.prototype.union !== "function") {
    Set.prototype.union = function union(other) {
      var result = new Set(this);
      for (var value of other) result.add(value);
      return result;
    };
    Set.prototype.intersection = function intersection(other) {
      var result = new Set();
      for (var value of this) if (other.has(value)) result.add(value);
      return result;
    };
    Set.prototype.difference = function difference(other) {
      var result = new Set();
      for (var value of this) if (!other.has(value)) result.add(value);
      return result;
    };
  }
  if (typeof AbortSignal.timeout !== "function") {
    AbortSignal.timeout = function timeout(ms) {
      var controller = new AbortController();
      setTimeout(function () {
        controller.abort(new DOMException("The operation timed out.", "TimeoutError"));
      }, ms);
      return controller.signal;
    };
  }
  if (typeof AbortSignal.any !== "function") {
    AbortSignal.any = function any(signals) {
      var controller = new AbortController();
      for (var signal of signals) {
        if (signal.aborted) {
          controller.abort(signal.reason);
          break;
        }
        signal.addEventListener("abort", function () { controller.abort(signal.reason); }, { once: true });
      }
      return controller.signal;
    };
  }
})();
// Compatibility bridge for the Tauri shell, injected before the page loads.
//
// The renderer calls `window.dbStudio.<namespace>.<method>(...)`. This script
// rebuilds that object inside the Tauri webview and forwards each call to the
// Rust shell, which forwards it to the Node sidecar over a pipe.
//
// The channel names match the preload contract exactly, so the renderer
// needs no change: `window.dbStudio` is reconstructed here from the same
// channel list the preload uses.
//
// This is a plain script, not a module: the Tauri init script runs before
// the page's own bundles, so it cannot rely on the bundler.

(function installTauriBridge() {
  if (window.dbStudio) return;

  // Tauri 2's JavaScript API lives in the `@tauri-apps/api` package, which
  // the renderer does not depend on: pulling the package in only for its
  // `invoke` wrapper would add a build dependency for four lines of code.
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

  function subscribe(eventName, listener) {
    var disposed = false;
    var unlisten;
    window.__TAURI__.event.listen(eventName, function (event) {
      if (!disposed) listener(event.payload);
    }).then(function (stop) {
      if (disposed) stop();
      else unlisten = stop;
    }).catch(function (error) { console.error(error); });
    return function () {
      disposed = true;
      if (unlisten) unlisten();
    };
  }

  window.dbStudio = {
    windowMenu: {
      popup: function (label, x, y) {
        return tauriInvoke("window_menu_popup", { label: label, x: x, y: y });
      },
      // The window buttons are HTML and follow the document theme, so there
      // are no native caption colours to switch.
      setDark: function () { return Promise.resolve(); },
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
      cancel: function (requestId) { return forward("ai:cancel", [requestId]); },
      onDelta: function (listener) {
        return subscribe("db-studio:ai-delta", listener);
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
      vectorSearch: "database:vector-search",
      query: "database:query",
      getCachedResult: "database:query:cached-result",
      getCachedCell: "database:query:cached-cell",
      exportQuery: "database:query:export",
      exportQueryGeoJsonTemp: "database:query:export-geojson-temp",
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
      chart: "bi:chart",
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
    gis: {
      ...namespace({
        inspect: "gis:inspect",
        preview: "gis:preview",
        validate: "gis:validate",
        inspectTable: "gis:inspect-table",
        import: "gis:import",
        export: "gis:export",
        convert: "gis:convert",
        cancel: "gis:cancel",
        editLoadFile: "gis:edit-load-file",
        editLoadDbTable: "gis:edit-load-db-table",
        editLoadDbQuery: "gis:edit-load-db-query",
        editExportFile: "gis:edit-export-file",
        editSaveDbNew: "gis:edit-save-db-new",
        editWriteDbBack: "gis:edit-write-db-back",
        editLoadReferenceImage: "gis:edit-load-reference-image",
      }),
      nativeEngineInfo: function () {
        return tauriInvoke("gis_native_engine_info", {});
      },
      nativeInspect: function (path, openOptions) {
        return tauriInvoke("gis_native_inspect", { path: path, openOptions: openOptions || null });
      },
      nativePreview: function (path, layerName, limit, openOptions) {
        return tauriInvoke("gis_native_preview", {
          path: path,
          layerName: layerName,
          limit: limit || 20,
          openOptions: openOptions || null,
        });
      },
      onProgress: function (listener) {
        return subscribe("db-studio:gis-progress", listener);
      },
    },
    gisAgent: {
      runtime: function () { return forward("gis-agent:runtime", []); },
      createSession: function (input) { return forward("gis-agent:session:create", [input || {}]); },
      addFiles: function (sessionId, files) { return forward("gis-agent:session:add-files", [sessionId, files || []]); },
      addGeoJson: function (sessionId, input) { return forward("gis-agent:session:add-geojson", [sessionId, input || {}]); },
      addPostgisTable: function (sessionId, input) { return forward("gis-agent:session:add-postgis-table", [sessionId, input || {}]); },
      authorizeConnection: function (sessionId, input) { return forward("gis-agent:session:authorize-connection", [sessionId, input || {}]); },
      revokeConnection: function (sessionId, connectionId) { return forward("gis-agent:session:revoke-connection", [sessionId, connectionId]); },
      previewLayer: function (sessionId, handleId, options) { return forward("gis-agent:session:preview-layer", [sessionId, handleId, options || {}]); },
      exportLayer: function (sessionId, handleId) { return forward("gis-agent:session:export-layer", [sessionId, handleId]); },
      getSession: function (sessionId) { return forward("gis-agent:session:get", [sessionId]); },
      closeSession: function (sessionId) { return forward("gis-agent:session:close", [sessionId]); },
      startRun: function (input) { return forward("gis-agent:run:start", [input || {}]); },
      resolveCheckpoint: function (runId, checkpointId, decision) {
        return forward("gis-agent:run:resolve-checkpoint", [runId, checkpointId, decision]);
      },
      pauseRun: function (runId) { return forward("gis-agent:run:pause", [runId]); },
      steerRun: function (runId, guidance) { return forward("gis-agent:run:steer", [runId, guidance]); },
      abortRun: function (runId, reason) { return forward("gis-agent:run:abort", [runId, reason]); },
      getRunEvents: function (runId) { return forward("gis-agent:run:events", [runId]); },
      getRunSnapshot: function (runId) { return forward("gis-agent:run:snapshot", [runId]); },
      exportRunLog: function (runId, format) { return forward("gis-agent:run:export-log", [runId, format]); },
      saveTemplate: function (runId, input) { return forward("gis-agent:template:save", [runId, input || {}]); },
      listTemplates: function () { return forward("gis-agent:template:list", []); },
      getTemplate: function (templateId) { return forward("gis-agent:template:get", [templateId]); },
      deleteTemplate: function (templateId) { return forward("gis-agent:template:delete", [templateId]); },
      runTemplate: function (input) { return forward("gis-agent:template:run", [input || {}]); },
      onEvent: function (listener) {
        return subscribe("db-studio:gis-agent-event", listener);
      },
    },
    harnessV2: {
      capabilities: function () { return forward("harness:v2:capabilities", []); },
      search: function (req) { return forward("harness:v2:search", [req || {}]); },
      describe: function (name, toolVersion) { return forward("harness:v2:describe", [{ name: name, toolVersion: toolVersion }]); },
      bind: function (path, kind) { return forward("harness:v2:bind", [{ path: path, kind: kind || "file" }]); },
      prepare: function (draft, bindings, catalogRevision) { return forward("harness:v2:prepare", [{ draft: draft, bindings: bindings || {}, catalogRevision: catalogRevision }]); },
      command: function (envelope) { return forward("harness:v2:command", [envelope]); },
      snapshot: function (runId) { return forward("harness:v2:snapshot", [runId]); },
      events: function (runId, afterSeq) { return forward("harness:v2:events", [runId, afterSeq || 0]); },
      artifact: function (runId, resourceId) { return forward("harness:v2:artifact", [runId, resourceId]); },
      onEvent: function (listener) { return subscribe("db-studio:harness-v2-event", listener); },
    },
    files: {
      ...namespace({
        rememberPath: "files:remember-path",
        openSql: "files:open-sql",
        saveSql: "files:save-sql",
        saveResult: "files:save-result",
        openVector: "files:open-vector",
        openImage: "files:open-image",
        openGisFiles: "files:open-gis-files",
        openVectorDirectory: "files:open-vector-directory",
        saveVector: "files:save-vector",
      }),
      pathForFile: function (file) { return typeof file?.path === "string" ? file.path : ""; },
      onDrop: function (listener) { return subscribe("tauri://drag-drop", listener); },
    },
    mapPrint: {
      estimate: function (spec) {
        return tauriInvoke("map_print_estimate", { spec: spec });
      },
      start: function (spec) {
        return tauriInvoke("map_print_start", { spec: spec });
      },
      cancel: function (jobId) {
        return tauriInvoke("map_print_cancel", { jobId: jobId });
      },
      openOutput: function (path, revealInFolder) {
        return tauriInvoke("map_print_open_output", { path: path, revealInFolder: Boolean(revealInFolder) });
      },
      pickOutputPath: function (format, defaultName) {
        return tauriInvoke("map_print_pick_output_path", { format: format, defaultName: defaultName || null });
      },
      pickIcon: function () {
        return tauriInvoke("map_print_pick_icon", {});
      },
      loadTemplate: function () {
        return tauriInvoke("map_print_load_template", {});
      },
      saveTemplate: function (content, defaultName) {
        return tauriInvoke("map_print_save_template", { content: content, defaultName: defaultName || null });
      },
      inspectFields: function (source) {
        return tauriInvoke("map_print_inspect_fields", { source: source });
      },
      classifyLayer: function (source, field, kind, method, classCount, baseSymbol) {
        return tauriInvoke("map_print_classify_layer", {
          source: source,
          field: field,
          kind: kind,
          method: method,
          classCount: classCount,
          baseSymbol: baseSymbol,
        });
      },
      stageTempGeojson: function (content) {
        return tauriInvoke("map_print_stage_temp_geojson", { content: content });
      },
      cleanupTemp: function (paths) {
        return tauriInvoke("map_print_cleanup_temp", { paths: paths || [] });
      },
      onProgress: function (listener) {
        return subscribe("map-print://progress", listener);
      },
    },
  };

  // Suppress the default browser/WebView2 right-click menu ("Back / Reload /
  // Inspect / Save as...") across the desktop shell. Bubble phase lets custom
  // app menus (object tree, connection cards, result grid) handle the event first.
  window.addEventListener("contextmenu", function suppressDefaultContextMenu(event) {
    event.preventDefault();
  });
})();

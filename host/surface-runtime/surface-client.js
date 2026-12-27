(function () {
  var PROTOCOL = "app-host-surface-bridge", VERSION = 3;
  var instanceId = null, seq = 0, pending = {}, eventCbs = [], inboxCbs = [], extEventCbs = [], readyRequested = false, preInit = [], preStates = [];
  var ctx = { appId: null, surface: null, capabilities: [], configSchema: null, config: {}, extensionContext: {}, hostContext: {}, theme: null, variables: {} };
  var appliedVariables = [];
  var lastHeight = -1, heightWatching = false;
  function send(msg) { try { window.parent.postMessage(msg, "*"); } catch (_) {} }
  function reportHeight() {
    if (instanceId === null) return;
    var doc = document.documentElement, body = document.body;
    var h = doc ? doc.getBoundingClientRect().height : 0;
    if (body && body.scrollHeight > h) h = body.scrollHeight;
    h = Math.ceil(h);
    if (h <= 0 || h === lastHeight) return;
    lastHeight = h;
    send({ protocol: PROTOCOL, v: VERSION, type: "resize", instanceId: instanceId, height: h });
  }
  function watchHeight() {
    if (heightWatching) return;
    heightWatching = true;
    reportHeight();
    try {
      if (typeof ResizeObserver !== "undefined") {
        var ro = new ResizeObserver(function () { reportHeight(); });
        if (document.documentElement) ro.observe(document.documentElement);
        if (document.body) ro.observe(document.body);
      }
    } catch (_) {}
    window.addEventListener("load", reportHeight);
  }
  function flush() {
    if (instanceId === null) return;
    if (readyRequested) {
      readyRequested = false;
      send({ protocol: PROTOCOL, v: VERSION, type: "ready", instanceId: instanceId });
    }
    var queued = preInit;
    preInit = [];
    queued.forEach(function (q) { dispatchOp(q.op, q.resolve, q.reject, q.onProgress); });
    var states = preStates;
    preStates = [];
    states.forEach(function (payload) { sendState(payload); });
    watchHeight();
  }
  function sendState(payload) {
    send({ protocol: PROTOCOL, v: VERSION, type: "extension-state", instanceId: instanceId, payload: payload });
  }
  function dispatchOp(op, resolve, reject, onProgress) {
    var id = ++seq;
    pending[id] = { resolve: resolve, reject: reject, onProgress: onProgress };
    send({ protocol: PROTOCOL, v: VERSION, type: "request", instanceId: instanceId, requestId: id, op: op });
  }
  function requestOp(op, onProgress) {
    return new Promise(function (resolve, reject) {
      if (instanceId === null) {
        preInit.push({ op: op, resolve: resolve, reject: reject, onProgress: onProgress });
        return;
      }
      dispatchOp(op, resolve, reject, onProgress);
    });
  }
  function base64(buffer) {
    var bytes = new Uint8Array(buffer), binary = "";
    for (var i = 0; i < bytes.length; i += 32768) binary += String.fromCharCode.apply(null, bytes.subarray(i, i + 32768));
    return btoa(binary);
  }
  // Sends a file to the host in parts and resolves once the host holds all of it.
  function putFile(file, onProgress) {
    var PART = 524288;
    function next(offset) {
      return file.slice(offset, offset + PART).arrayBuffer().then(function (buffer) {
        return requestOp({ kind: "put-file-part", part: { offsetBytes: offset, totalBytes: file.size, contentBase64: base64(buffer) } });
      }).then(function (status) {
        if (typeof onProgress === "function") { try { onProgress(status); } catch (_) {} }
        return status.sha256 ? status : next(status.received_bytes);
      });
    }
    return next(0);
  }
  function applyTheme(theme, variables) {
    if (theme !== "light" && theme !== "dark") return;
    ctx.theme = theme;
    var root = document.documentElement;
    if (root) {
      root.setAttribute("data-theme", theme);
      root.style.colorScheme = theme;
      appliedVariables.forEach(function (name) { root.style.removeProperty(name); });
      appliedVariables = [];
      if (variables && typeof variables === "object") Object.keys(variables).forEach(function (name) {
        var value = variables[name];
        if (/^--(?:color|app-color)-[a-z0-9-]+$/.test(name) && typeof value === "string" && value.length <= 80) {
          root.style.setProperty(name, value);
          appliedVariables.push(name);
        }
      });
    }
    ctx.variables = variables && typeof variables === "object" ? variables : {};
    if (window.appHost) {
      window.appHost.theme = theme;
      window.appHost.variables = ctx.variables;
    }
  }
  window.addEventListener("message", function (e) {
    if (e.source !== window.parent) return;
    var m = e.data;
    if (!m || m.protocol !== PROTOCOL || m.v !== VERSION) return;
    if (m.type === "init") {
      if (instanceId !== null && instanceId !== m.instanceId) {
        Object.keys(pending).forEach(function (id) {
          pending[id].reject(new Error("Surface binding replaced"));
        });
        pending = {};
      }
      instanceId = m.instanceId;
      ctx.appId = m.appId;
      ctx.surface = m.surface;
      ctx.capabilities = m.capabilities || [];
      ctx.configSchema = m.configSchema;
      ctx.config = m.config || {};
      ctx.extensionContext = m.extensionContext || {};
      ctx.hostContext = m.hostContext || {};
      applyTheme(m.theme, m.variables);
      var h = window.appHost;
      h.appId = ctx.appId;
      h.surface = ctx.surface;
      h.capabilities = ctx.capabilities;
      h.configSchema = ctx.configSchema;
      h.config = ctx.config;
      h.extensionContext = ctx.extensionContext;
      h.hostContext = ctx.hostContext;
      flush();
      if (typeof h._oninit === "function") { try { h._oninit(ctx); } catch (_) {} }
    } else if (m.type === "response") {
      if (m.instanceId !== undefined && m.instanceId !== instanceId) return;
      var p = pending[m.requestId];
      if (!p) return;
      delete pending[m.requestId];
      if (m.ok) p.resolve(m.result); else p.reject(new Error(m.error || "request failed"));
    } else if (m.type === "progress") {
      if (m.instanceId !== undefined && m.instanceId !== instanceId) return;
      var active = pending[m.requestId];
      if (active && typeof active.onProgress === "function") { try { active.onProgress(m.value); } catch (_) {} }
    } else if (m.type === "inbox-ready") {
      inboxCbs.forEach(function (cb) { try { cb(); } catch (_) {} });
    } else if (m.type === "event") {
      eventCbs.forEach(function (cb) { try { cb(); } catch (_) {} });
    } else if (m.type === "extension-event") {
      var payload = m.payload && typeof m.payload === "object" ? m.payload : {};
      extEventCbs.forEach(function (cb) { try { cb(payload); } catch (_) {} });
    } else if (m.type === "theme") {
      applyTheme(m.theme, m.variables);
      reportHeight();
    }
  });
  window.appHost = {
    ready: function () { readyRequested = true; flush(); },
    reportError: function (msg) { if (instanceId !== null) send({ protocol: PROTOCOL, v: VERSION, type: "error", instanceId: instanceId, message: String(msg) }); },
    invoke: function (capability, input, goal, onProgress) { return requestOp({ kind: "invoke", capability: capability, input: input || {}, data_scope: { kind: "none" }, goal: goal || "" }, onProgress); },
    invokeScoped: function (capability, input, dataScope, goal, onProgress) { return requestOp({ kind: "invoke", capability: capability, input: input || {}, data_scope: dataScope, goal: goal || "" }, onProgress); },
    cancelRun: function (runId) { return requestOp({ kind: "cancel-run", runId: String(runId) }); },
    getConfig: function () { return requestOp({ kind: "get-config" }); },
    updateConfig: function (config) { return requestOp({ kind: "update-config", config: config || {} }); },
    compareUpdateConfig: function (expected, config) { return requestOp({ kind: "compare-update-config", expected: expected || {}, config: config || {} }); },
    getState: function (key) { return requestOp({ kind: "get-state", key: String(key) }); },
    putState: function (key, expectedRevision, value) { return requestOp({ kind: "put-state", key: String(key), expectedRevision: expectedRevision, value: value === null ? null : value || {} }); },
    data: {
      v1: {
        get: function (collection, id) { return requestOp({ kind: "data-v1", request: { kind: "get", collection: String(collection), id: String(id) } }); },
        list: function (collection, query) { return requestOp({ kind: "data-v1", request: { kind: "list", collection: String(collection), query: query || {} } }); },
        create: function (collection, value) { return requestOp({ kind: "data-v1", request: { kind: "create", collection: String(collection), value: value || {} } }); },
        replace: function (collection, id, expectedRevision, value) { return requestOp({ kind: "data-v1", request: { kind: "replace", collection: String(collection), id: String(id), expectedRevision: expectedRevision, value: value || {} } }); },
        delete: function (collection, id, expectedRevision) { return requestOp({ kind: "data-v1", request: { kind: "delete", collection: String(collection), id: String(id), expectedRevision: expectedRevision } }); },
        transaction: function (operations) { return requestOp({ kind: "data-v1", request: { kind: "transaction", operations: Array.isArray(operations) ? operations : [] } }); }
      },
      v2: {
        readSnapshot: function (request) { return requestOp({ kind: "data-v2", request: { kind: "read-snapshot", ...(request && request.expectedGeneration === undefined ? {} : { expectedGeneration: request && request.expectedGeneration }), reads: Array.isArray(request && request.reads) ? request.reads : [] } }); },
        get: function (request) { return requestOp({ kind: "data-v2", request: { kind: "get", collection: String(request.collection), id: String(request.id), ...(request.expectedGeneration === undefined ? {} : { expectedGeneration: request.expectedGeneration }) } }); },
        list: function (request) { return requestOp({ kind: "data-v2", request: { kind: "list", collection: String(request.collection), ...(request.query === undefined ? {} : { query: request.query }), ...(request.expectedGeneration === undefined ? {} : { expectedGeneration: request.expectedGeneration }) } }); },
        getDocument: function (request) { return requestOp({ kind: "data-v2", request: { kind: "get-document", collection: String(request.collection), id: String(request.id), offset: request.offset, length: request.length, ...(request.expectedGeneration === undefined ? {} : { expectedGeneration: request.expectedGeneration }) } }); },
        listDocuments: function (request) { return requestOp({ kind: "data-v2", request: { kind: "list-documents", collection: String(request.collection), ...(request.after === undefined ? {} : { after: request.after }), ...(request.limit === undefined ? {} : { limit: request.limit }), ...(request.expectedGeneration === undefined ? {} : { expectedGeneration: request.expectedGeneration }) } }); },
        create: function (request) { return requestOp({ kind: "data-v2", request: { kind: "create", mutationId: String(request.mutationId), expectedGeneration: request.expectedGeneration, collection: String(request.collection), value: request.value || {} } }); },
        replace: function (request) { return requestOp({ kind: "data-v2", request: { kind: "replace", mutationId: String(request.mutationId), expectedGeneration: request.expectedGeneration, collection: String(request.collection), id: String(request.id), expectedRevision: request.expectedRevision, value: request.value || {} } }); },
        delete: function (request) { return requestOp({ kind: "data-v2", request: { kind: "delete", mutationId: String(request.mutationId), expectedGeneration: request.expectedGeneration, collection: String(request.collection), id: String(request.id), expectedRevision: request.expectedRevision } }); },
        beginBatch: function (request) { return requestOp({ kind: "data-v2", request: { kind: "begin-batch", mutationId: String(request.mutationId), expectedGeneration: request.expectedGeneration, operations: Array.isArray(request.operations) ? request.operations : [], documents: Array.isArray(request.documents) ? request.documents : [] } }); },
        appendBatchOperations: function (request) { return requestOp({ kind: "data-v2", request: { kind: "append-batch-operations", mutationId: String(request.mutationId), batchId: String(request.batchId), operations: Array.isArray(request.operations) ? request.operations : [] } }); },
        appendDocumentChunk: function (request) { return requestOp({ kind: "data-v2", request: { kind: "append-document-chunk", mutationId: String(request.mutationId), batchId: String(request.batchId), documentId: String(request.documentId), chunkIndex: request.chunkIndex, contentBase64: String(request.contentBase64) } }); },
        commitBatch: function (request) { return requestOp({ kind: "data-v2", request: { kind: "commit-batch", mutationId: String(request.mutationId), batchId: String(request.batchId) } }); },
        abortBatch: function (request) { return requestOp({ kind: "data-v2", request: { kind: "abort-batch", mutationId: String(request.mutationId), batchId: String(request.batchId) } }); }
      }
    },
    files: {
      resources: function () { return requestOp({ kind: "list-file-resources" }); },
      put: putFile,
      read: function (request, goal) { return requestOp({ kind: "read-file", request: { resourceId: String(request.resourceId), relativePath: request.relativePath ? String(request.relativePath) : null, maxBytes: request.maxBytes, goal: goal || "" } }); }
    },
    listArtifacts: function () { return requestOp({ kind: "list-artifacts" }); },
    listEvents: function () { return requestOp({ kind: "list-events" }); },
    inboxStatus: function () { return requestOp({ kind: "inbox-status" }); },
    drainInbox: function () { return requestOp({ kind: "drain-inbox" }); },
    onInboxReady: function (cb) { if (typeof cb === "function") inboxCbs.push(cb); },
    onEvent: function (cb) { if (typeof cb === "function") eventCbs.push(cb); },
    onExtensionEvent: function (cb) { if (typeof cb === "function") extEventCbs.push(cb); },
    publishExtensionState: function (payload) {
      var value = payload && typeof payload === "object" ? payload : {};
      if (instanceId === null) { preStates.push(value); return; }
      sendState(value);
    },
    onInit: function (cb) { window.appHost._oninit = cb; if (instanceId !== null && typeof cb === "function") { try { cb(ctx); } catch (_) {} } },
    appId: null, surface: null, capabilities: [], configSchema: null, config: {}, extensionContext: {}, hostContext: {}, theme: null, variables: {}
  };
  window.addEventListener("error", function (ev) { window.appHost.reportError(ev && ev.message || "script error"); });
})();

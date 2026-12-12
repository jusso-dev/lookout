"use strict";

(function () {
  const SPEC_URL = "/api/v1/openapi.json";
  const METHODS = ["get", "post", "put", "patch", "delete"];
  const UNSAFE = new Set(["POST", "PUT", "PATCH", "DELETE"]);

  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  };

  let spec = null;

  function resolveRef(schema, depth) {
    if (!schema || typeof schema !== "object") return schema;
    if ((depth || 0) > 8) return schema;
    if (schema.$ref && typeof schema.$ref === "string") {
      const prefix = "#/components/schemas/";
      if (schema.$ref.startsWith(prefix)) {
        const name = schema.$ref.slice(prefix.length);
        const target = spec && spec.components && spec.components.schemas && spec.components.schemas[name];
        if (target) return Object.assign({ _refName: name }, resolveRef(target, (depth || 0) + 1));
      }
    }
    return schema;
  }

  function schemaLabel(raw) {
    if (!raw || typeof raw !== "object") return "any";
    if (raw.$ref && typeof raw.$ref === "string") {
      return raw.$ref.replace("#/components/schemas/", "");
    }
    if (Array.isArray(raw.type)) {
      return raw.type.join(" | ");
    }
    if (raw.type === "array" && raw.items) {
      return schemaLabel(raw.items) + "[]";
    }
    if (raw.format) {
      return (raw.type || "string") + " (" + raw.format + ")";
    }
    if (raw.enum) {
      return raw.enum.join(" | ");
    }
    return raw.type || "object";
  }

  function exampleFromSchema(raw, depth) {
    if (!raw || typeof raw !== "object" || (depth || 0) > 4) return {};
    const s = resolveRef(raw, depth || 0);
    if (s.example !== undefined) return s.example;
    if (Array.isArray(s.enum) && s.enum.length > 0) return s.enum[0];
    const t = Array.isArray(s.type) ? s.type.find((x) => x !== "null") || "string" : s.type;
    if (t === "object" || s.properties) {
      const out = {};
      const props = s.properties || {};
      const required = new Set(s.required || []);
      for (const [key, prop] of Object.entries(props)) {
        if (required.size === 0 || required.has(key)) {
          out[key] = exampleFromSchema(prop, (depth || 0) + 1);
        }
      }
      return out;
    }
    if (t === "array") {
      return s.items ? [exampleFromSchema(s.items, (depth || 0) + 1)] : [];
    }
    if (t === "boolean") return true;
    if (t === "integer" || t === "number") return 0;
    if (s.format === "uuid") return "00000000-0000-0000-0000-000000000000";
    if (s.format === "date-time") return "2026-01-01T00:00:00Z";
    return "string";
  }

  function getAuthHeaders(method) {
    const mode = document.getElementById("auth-mode").value;
    const headers = {};
    if (mode === "bearer") {
      const token = document.getElementById("bearer-token").value.trim();
      if (token) headers["Authorization"] = "Bearer " + token;
    } else if (mode === "session" && UNSAFE.has(method)) {
      const csrf = document.getElementById("csrf-token").value.trim();
      if (csrf) headers["X-CSRF-Token"] = csrf;
    }
    return headers;
  }

  function setupAuthControls() {
    const modeSelect = document.getElementById("auth-mode");
    const bearerBox = document.getElementById("bearer-fields");
    const sessionBox = document.getElementById("session-fields");
    const update = () => {
      const v = modeSelect.value;
      bearerBox.classList.toggle("hidden", v !== "bearer");
      sessionBox.classList.toggle("hidden", v !== "session");
    };
    modeSelect.addEventListener("change", update);
    update();

    const csrfBtn = document.getElementById("load-csrf-btn");
    const csrfStatus = document.getElementById("csrf-status");
    const csrfInput = document.getElementById("csrf-token");
    csrfBtn.addEventListener("click", async () => {
      csrfStatus.textContent = "Checking /api/v1/auth/session...";
      try {
        const res = await fetch("/api/v1/auth/session", { credentials: "same-origin" });
        const data = await res.json();
        if (data && data.csrf_token) {
          csrfInput.value = data.csrf_token;
          csrfStatus.textContent = "Loaded CSRF token from active session.";
        } else if (data && data.auth_mode === "none") {
          csrfStatus.textContent = "Auth mode is none; no CSRF token needed.";
        } else {
          csrfStatus.textContent = "No active browser session found.";
        }
      } catch (err) {
        csrfStatus.textContent = "Failed to query session: " + String(err);
      }
    });
  }

  function buildTryPanel(methodUpper, pathTemplate, op) {
    const box = el("div", "try-box");
    box.appendChild(el("h3", null, "Try it"));

    const params = op.parameters || [];
    const pathInputs = new Map();
    const queryInputs = new Map();

    if (params.length > 0) {
      const grid = el("div", "try-grid");
      for (const param of params) {
        const wrap = el("div");
        const label = el(
          "label",
          "field-label",
          param.name + " (" + param.in + (param.required ? ", required" : "") + ")",
        );
        const input = el("input", "input");
        input.type = "text";
        input.placeholder = schemaLabel(param.schema);
        wrap.appendChild(label);
        wrap.appendChild(input);
        grid.appendChild(wrap);
        if (param.in === "path") pathInputs.set(param.name, input);
        if (param.in === "query") queryInputs.set(param.name, input);
      }
      box.appendChild(grid);
    }

    let bodyInput = null;
    let bodyContentType = "application/json";
    if (op.requestBody && op.requestBody.content) {
      const contentTypes = Object.keys(op.requestBody.content);
      bodyContentType = contentTypes.includes("application/json")
        ? "application/json"
        : contentTypes[0] || "application/json";
      const media = op.requestBody.content[bodyContentType];
      const label = el("label", "field-label", "Request body (" + bodyContentType + ")");
      bodyInput = el("textarea", "code-input");
      if (bodyContentType === "application/json" && media && media.schema) {
        bodyInput.value = JSON.stringify(exampleFromSchema(media.schema, 0), null, 2);
      }
      box.appendChild(label);
      box.appendChild(bodyInput);
    }

    const actions = el("div", "try-actions");
    const sendBtn = el("button", "btn", "Send " + methodUpper);
    sendBtn.type = "button";
    const clearBtn = el("button", "btn btn-secondary", "Clear");
    clearBtn.type = "button";
    actions.appendChild(sendBtn);
    actions.appendChild(clearBtn);
    box.appendChild(actions);

    const meta = el("div", "response-meta hidden");
    const pre = el("pre", "code-block hidden");
    box.appendChild(meta);
    box.appendChild(pre);

    clearBtn.addEventListener("click", () => {
      meta.classList.add("hidden");
      pre.classList.add("hidden");
      meta.textContent = "";
      pre.textContent = "";
    });

    sendBtn.addEventListener("click", async () => {
      let url = pathTemplate;
      for (const [name, input] of pathInputs.entries()) {
        const val = input.value.trim();
        url = url.replace("{" + name + "}", encodeURIComponent(val));
      }
      const qs = new URLSearchParams();
      for (const [name, input] of queryInputs.entries()) {
        const val = input.value.trim();
        if (val !== "") qs.set(name, val);
      }
      const fullUrl = qs.toString() ? url + "?" + qs.toString() : url;
      const headers = getAuthHeaders(methodUpper);
      headers["Accept"] = "application/json, application/problem+json, text/plain";

      const init = {
        method: methodUpper,
        headers,
        credentials: "same-origin",
      };
      if (bodyInput && bodyInput.value.trim() !== "") {
        headers["Content-Type"] = bodyContentType;
        init.body = bodyInput.value;
      }

      sendBtn.disabled = true;
      meta.classList.remove("hidden");
      meta.textContent = "Sending " + methodUpper + " " + fullUrl + "...";
      pre.classList.add("hidden");

      const started = performance.now();
      try {
        const res = await fetch(fullUrl, init);
        const elapsed = Math.round(performance.now() - started);
        const text = await res.text();
        meta.textContent = "";
        meta.appendChild(
          el("span", res.ok ? "status-ok" : "status-err", "HTTP " + res.status + " " + res.statusText),
        );
        meta.appendChild(el("span", null, elapsed + " ms"));
        const ct = res.headers.get("content-type");
        if (ct) meta.appendChild(el("span", null, ct));
        const reqId = res.headers.get("x-request-id");
        if (reqId) meta.appendChild(el("span", null, "X-Request-Id: " + reqId));

        let display = text;
        if (text) {
          try {
            display = JSON.stringify(JSON.parse(text), null, 2);
          } catch (_) {
            display = text;
          }
        } else {
          display = "(empty body)";
        }
        pre.textContent = display;
        pre.classList.remove("hidden");
      } catch (err) {
        meta.textContent = "";
        meta.appendChild(el("span", "status-err", "Request failed: " + String(err)));
      } finally {
        sendBtn.disabled = false;
      }
    });

    return box;
  }

  function buildEndpointCard(method, pathTemplate, op) {
    const details = el("details", "endpoint");
    details.dataset.search = (
      method +
      " " +
      pathTemplate +
      " " +
      (op.summary || "") +
      " " +
      (op.tags || []).join(" ")
    ).toLowerCase();

    const summary = el("summary");
    summary.appendChild(el("span", "method method-" + method, method));
    summary.appendChild(el("code", "endpoint-path", pathTemplate));
    if (op.summary) summary.appendChild(el("span", "endpoint-summary", op.summary));
    details.appendChild(summary);

    const body = el("div", "endpoint-body");
    if (op.description) {
      body.appendChild(el("p", "muted", op.description));
    }

    if (op.security && op.security.length > 0) {
      const secNames = op.security
        .map((obj) => Object.keys(obj).join(" + "))
        .filter(Boolean)
        .join(" OR ");
      if (secNames) {
        body.appendChild(el("p", "hint", "Auth: " + secNames));
      }
    }

    const params = op.parameters || [];
    if (params.length > 0) {
      const wrap = el("div");
      wrap.appendChild(el("h3", null, "Parameters"));
      const tw = el("div", "table-wrap");
      const table = el("table");
      const thead = el("thead");
      const hrow = el("tr");
      for (const h of ["Name", "In", "Type", "Required", "Description"]) {
        hrow.appendChild(el("th", null, h));
      }
      thead.appendChild(hrow);
      table.appendChild(thead);
      const tbody = el("tbody");
      for (const p of params) {
        const tr = el("tr");
        const nameTd = el("td");
        nameTd.appendChild(el("code", null, p.name));
        tr.appendChild(nameTd);
        tr.appendChild(el("td", null, p.in));
        tr.appendChild(el("td", null, schemaLabel(p.schema)));
        tr.appendChild(el("td", null, p.required ? "yes" : "no"));
        tr.appendChild(el("td", null, p.description || ""));
        tbody.appendChild(tr);
      }
      table.appendChild(tbody);
      tw.appendChild(table);
      wrap.appendChild(tw);
      body.appendChild(wrap);
    }

    if (op.requestBody && op.requestBody.content) {
      const wrap = el("div");
      wrap.appendChild(el("h3", null, "Request Body"));
      for (const [ct, media] of Object.entries(op.requestBody.content)) {
        wrap.appendChild(el("p", "hint", ct + " — " + schemaLabel(media.schema)));
      }
      body.appendChild(wrap);
    }

    if (op.responses) {
      const wrap = el("div");
      wrap.appendChild(el("h3", null, "Responses"));
      const tw = el("div", "table-wrap");
      const table = el("table");
      const thead = el("thead");
      const hrow = el("tr");
      for (const h of ["Status", "Description", "Content / Schema"]) {
        hrow.appendChild(el("th", null, h));
      }
      thead.appendChild(hrow);
      table.appendChild(thead);
      const tbody = el("tbody");
      for (const [code, resp] of Object.entries(op.responses)) {
        const tr = el("tr");
        const codeTd = el("td");
        codeTd.appendChild(el("code", null, code));
        tr.appendChild(codeTd);
        tr.appendChild(el("td", null, resp.description || ""));
        const mediaParts = [];
        if (resp.content) {
          for (const [ct, m] of Object.entries(resp.content)) {
            mediaParts.push(ct + " (" + schemaLabel(m.schema) + ")");
          }
        }
        tr.appendChild(el("td", null, mediaParts.join(", ") || "—"));
        tbody.appendChild(tr);
      }
      table.appendChild(tbody);
      tw.appendChild(table);
      wrap.appendChild(tw);
      body.appendChild(wrap);
    }

    body.appendChild(buildTryPanel(method.toUpperCase(), pathTemplate, op));
    details.appendChild(body);
    return details;
  }

  function renderErrorsFromDescription(description) {
    const wrap = document.getElementById("errors-table-wrap");
    wrap.textContent = "";
    const lines = (description || "").split("\n");
    const rows = [];
    for (const line of lines) {
      if (line.startsWith("| ") && !line.startsWith("| Status ") && !line.startsWith("| ---")) {
        const cells = line
          .split("|")
          .slice(1, -1)
          .map((c) => c.trim().replace(/^`|`$/g, ""));
        if (cells.length >= 4) rows.push(cells);
      }
    }
    if (rows.length === 0) return;

    const table = el("table");
    const thead = el("thead");
    const hr = el("tr");
    for (const h of ["Status", "Code", "Type URI", "Description"]) {
      hr.appendChild(el("th", null, h));
    }
    thead.appendChild(hr);
    table.appendChild(thead);

    const tbody = el("tbody");
    for (const r of rows) {
      const tr = el("tr");
      tr.appendChild(el("td", null, r[0]));
      const codeTd = el("td");
      codeTd.appendChild(el("code", null, r[1]));
      tr.appendChild(codeTd);
      const uriTd = el("td");
      uriTd.appendChild(el("code", null, r[2]));
      tr.appendChild(uriTd);
      tr.appendChild(el("td", null, r[3]));
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    wrap.appendChild(table);
    document.getElementById("errors-section").classList.remove("hidden");
  }

  function renderSchemas(schemas) {
    const root = document.getElementById("schemas-root");
    root.textContent = "";
    const entries = Object.entries(schemas || {}).sort((a, b) => a[0].localeCompare(b[0]));
    if (entries.length === 0) return;
    for (const [name, schema] of entries) {
      const card = el("details", "schema-card");
      card.appendChild(el("summary", null, name));
      card.appendChild(el("pre", "code-block", JSON.stringify(schema, null, 2)));
      root.appendChild(card);
    }
    document.getElementById("schemas-section").classList.remove("hidden");
  }

  function renderSpec(doc) {
    spec = doc;
    document.getElementById("api-title").textContent = (doc.info && doc.info.title) || "Lookout API";
    document.getElementById("api-version").textContent =
      "v" + ((doc.info && doc.info.version) || "0.1.0");
    document.getElementById("openapi-version").textContent = "OpenAPI " + (doc.openapi || "3.1.0");

    const descRoot = document.getElementById("api-description");
    descRoot.textContent = "";
    const intro = ((doc.info && doc.info.description) || "").split("\n| Status ")[0];
    for (const para of intro.split("\n\n")) {
      const trimmed = para.trim();
      if (!trimmed) continue;
      if (trimmed.startsWith("## ")) {
        descRoot.appendChild(el("h3", null, trimmed.slice(3)));
      } else {
        descRoot.appendChild(el("p", null, trimmed));
      }
    }
    document.getElementById("overview-section").classList.remove("hidden");

    const tagDescriptions = new Map();
    for (const t of doc.tags || []) {
      tagDescriptions.set(t.name, t.description || "");
    }

    const groups = new Map();
    for (const t of doc.tags || []) {
      groups.set(t.name, []);
    }

    const paths = doc.paths || {};
    for (const [pathTemplate, pathItem] of Object.entries(paths)) {
      for (const method of METHODS) {
        const op = pathItem[method];
        if (!op) continue;
        const tag = (op.tags && op.tags[0]) || "General";
        if (!groups.has(tag)) groups.set(tag, []);
        groups.get(tag).push({ method, pathTemplate, op });
      }
    }

    const nav = document.getElementById("tag-nav");
    const root = document.getElementById("endpoints-root");
    nav.textContent = "";
    root.textContent = "";

    for (const [tag, ops] of groups.entries()) {
      if (ops.length === 0) continue;
      const slug = "tag-" + tag.toLowerCase().replace(/[^a-z0-9]+/g, "-");

      const li = el("li");
      const link = el("a");
      link.href = "#" + slug;
      link.appendChild(el("span", null, tag));
      link.appendChild(el("span", "nav-count", ops.length));
      li.appendChild(link);
      nav.appendChild(li);

      const groupEl = el("section", "tag-group");
      groupEl.id = slug;
      const header = el("div", "tag-header");
      header.appendChild(el("h2", null, tag));
      const tagDesc = tagDescriptions.get(tag);
      if (tagDesc) header.appendChild(el("span", "muted", tagDesc));
      groupEl.appendChild(header);

      for (const item of ops) {
        groupEl.appendChild(buildEndpointCard(item.method, item.pathTemplate, item.op));
      }
      root.appendChild(groupEl);
    }

    for (const [label, href] of [
      ["Error Model (RFC 9457)", "#section-errors"],
      ["Schemas", "#section-schemas"],
    ]) {
      const li = el("li");
      const a = el("a", null, label);
      a.href = href;
      li.appendChild(a);
      nav.appendChild(li);
    }

    renderErrorsFromDescription(doc.info && doc.info.description);
    renderSchemas(doc.components && doc.components.schemas);

    const filterInput = document.getElementById("endpoint-filter");
    filterInput.addEventListener("input", () => {
      const q = filterInput.value.trim().toLowerCase();
      for (const group of root.querySelectorAll(".tag-group")) {
        let visible = 0;
        for (const card of group.querySelectorAll(".endpoint")) {
          const match = !q || (card.dataset.search || "").includes(q);
          card.classList.toggle("hidden", !match);
          if (match) visible++;
        }
        group.classList.toggle("hidden", visible === 0);
      }
    });

    document.getElementById("status-banner").classList.add("hidden");
  }

  async function init() {
    setupAuthControls();
    const banner = document.getElementById("status-banner");
    try {
      const res = await fetch(SPEC_URL, { headers: { Accept: "application/json" } });
      if (!res.ok) {
        throw new Error("HTTP " + res.status + " loading " + SPEC_URL);
      }
      const doc = await res.json();
      renderSpec(doc);
    } catch (err) {
      banner.className = "banner banner-error";
      banner.textContent = "Could not load OpenAPI specification: " + String(err);
    }
  }

  document.addEventListener("DOMContentLoaded", init);
})();

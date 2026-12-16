// Windfall dashboard. Zero dependencies, zero external requests.
// High-frequency updates are batched into one requestAnimationFrame paint.

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

const state = {
  token: localStorage.getItem("windfall_token") || "",
  theme: localStorage.getItem("windfall_theme") || "dark",
  mode: "dry-run",
  status: null,
  runs: [],
  replay: null,
  scrubAt: 0,
};

// ---------- render batching ----------

let dirty = new Set();
let raf = 0;
function schedule(render) {
  dirty.add(render);
  if (!raf) {
    raf = requestAnimationFrame(() => {
      raf = 0;
      const work = dirty;
      dirty = new Set();
      for (const fn of work) fn();
    });
  }
}

// ---------- api ----------

async function api(path, { method = "GET", body } = {}) {
  const headers = {};
  if (body) headers["content-type"] = "application/json";
  if (state.token) headers["authorization"] = `Bearer ${state.token}`;
  const res = await fetch(path, { method, headers, body: body ? JSON.stringify(body) : undefined });
  const text = await res.text();
  let json = null;
  try { json = text ? JSON.parse(text) : null; } catch { json = { raw: text }; }
  if (!res.ok) throw new Error((json && (json.error || json.message)) || `HTTP ${res.status}`);
  return json;
}

// ---------- toast ----------

let toastTimer = 0;
function toast(message, tone = "info") {
  const el = $("#toast");
  el.textContent = message;
  el.dataset.tone = tone;
  el.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove("show"), 3200);
}

// ---------- theme ----------

function applyTheme() {
  const root = document.documentElement;
  if (state.theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", state.theme);
}
applyTheme();

$("#theme-toggle").addEventListener("click", () => {
  state.theme = state.theme === "dark" ? "light" : state.theme === "light" ? "system" : "dark";
  localStorage.setItem("windfall_theme", state.theme);
  applyTheme();
  toast(`Theme: ${state.theme}`);
});

// ---------- tabs (roving tabindex + arrow keys) ----------

const panels = { overview: "#panel-overview", replay: "#panel-replay", metrics: "#panel-metrics", compare: "#panel-compare", settings: "#panel-settings" };
function showTab(name) {
  for (const [tab, panel] of Object.entries(panels)) $(panel).hidden = tab !== name;
  $$(".wf-nav-item").forEach((b) => {
    if (b.dataset.tab === name) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  });
  if (name === "replay") loadRuns();
  if (name === "metrics") loadMetrics();
  if (name === "compare") loadCompare();
}
$$(".wf-nav-item").forEach((btn, _i, all) => {
  btn.addEventListener("click", () => showTab(btn.dataset.tab));
  btn.addEventListener("keydown", (e) => {
    const idx = all.indexOf(btn);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const next = all[(idx + (e.key === "ArrowDown" ? 1 : -1) + all.length) % all.length];
      next.focus();
      showTab(next.dataset.tab);
    }
  });
});

// ---------- segmented mode control (roving tabindex) ----------

const modeNotes = {
  "dry-run": "Shows what it would do. Nothing is clicked.",
  background: "Acts inside the target app. Your pointer stays put.",
  drive: "Uses your real mouse and keyboard. Move them to take over.",
  guide: "Explains, points and draws. Never acts.",
};
const modeTabs = $$("#mode-switch [role=tab]");
function selectMode(mode, focus = false) {
  state.mode = mode;
  modeTabs.forEach((t) => {
    const on = t.dataset.mode === mode;
    t.setAttribute("aria-selected", String(on));
    t.tabIndex = on ? 0 : -1;
    if (on && focus) t.focus();
  });
  $("#mode-note").textContent = modeNotes[mode] || "";
}
modeTabs.forEach((tab, i, all) => {
  tab.addEventListener("click", () => {
    selectMode(tab.dataset.mode);
    saveMode(tab.dataset.mode);
  });
  tab.addEventListener("keydown", (e) => {
    const keys = ["ArrowLeft", "ArrowRight", "Home", "End"];
    if (!keys.includes(e.key)) return;
    e.preventDefault();
    let j = i;
    if (e.key === "ArrowLeft") j = (i - 1 + all.length) % all.length;
    if (e.key === "ArrowRight") j = (i + 1) % all.length;
    if (e.key === "Home") j = 0;
    if (e.key === "End") j = all.length - 1;
    selectMode(all[j].dataset.mode, true);
    saveMode(all[j].dataset.mode);
  });
});

async function saveMode(mode) {
  try {
    const r = await api("/api/mode", { method: "POST", body: { mode } });
    toast(r.message || `Mode: ${mode}`);
  } catch (e) {
    toast(`Could not switch mode: ${e.message}`, "error");
  }
}

// ---------- stop ----------

$("#stop-btn").addEventListener("click", async () => {
  try {
    await api("/api/stop", { method: "POST", body: {} });
    toast("Stopped");
  } catch (e) {
    toast(`Could not stop: ${e.message}`, "error");
  }
});

// ---------- ask / dry run ----------

$("#ask-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const text = $("#ask-input").value.trim();
  if (!text) return;
  try {
    const r = await api("/api/task", { method: "POST", body: { text, mode: state.mode } });
    toast(r.message || "Task started");
    $("#ask-input").value = "";
    pushFeed({ kind: "ran", text: `task: ${text}` });
  } catch (err) {
    toast(`Could not start: ${err.message}`, "error");
  }
});

// ---------- feed ----------

const feedItems = [];
function pushFeed(item) {
  feedItems.unshift({ ...item, at: Date.now() });
  while (feedItems.length > 40) feedItems.pop();
  schedule(renderFeed);
}
function renderFeed() {
  const ul = $("#feed");
  ul.replaceChildren(
    ...feedItems.map((f) => {
      const li = document.createElement("li");
      li.dataset.kind = f.kind || "info";
      const t = document.createElement("time");
      t.textContent = new Date(f.at).toLocaleTimeString();
      const span = document.createElement("span");
      span.textContent = f.text;
      li.append(t, span);
      return li;
    }),
  );
  $("#feed-count").textContent = String(feedItems.length);
}

// ---------- safety log ----------

function pushSafety(text, kind = "confirm") {
  schedule(() => {
    const li = document.createElement("li");
    li.dataset.kind = kind;
    li.textContent = text;
    const ul = $("#safety-log");
    ul.prepend(li);
    while (ul.children.length > 12) ul.lastChild.remove();
  });
}

// ---------- six clocks ----------

function renderClocks(clocks) {
  const max = Math.max(...Object.values(clocks), 1);
  for (const [name, ms] of Object.entries(clocks)) {
    const fill = $(`.wf-waterfall .fill[data-clock="${name}"]`);
    const num = fill && fill.parentElement.parentElement.querySelector(".num");
    if (fill) fill.style.width = `${Math.min(100, (ms / max) * 100)}%`;
    if (num) num.textContent = ms >= 1 ? `${ms.toFixed(0)} ms` : `${(ms * 1000).toFixed(0)} µs`;
  }
}

// ---------- status ----------

async function loadStatus() {
  try {
    const s = await api("/api/status");
    state.status = s;
    schedule(renderStatus);
    if (s.mode) selectMode(s.mode);
    if (s.clocks) renderClocks(s.clocks);
  } catch {
    /* daemon may be restarting; keep the last state */
  }
}

function renderStatus() {
  const s = state.status || {};
  const badge = $("#status-badge");
  badge.textContent = s.label || "Idle";
  badge.dataset.state = s.state || "idle";
  const pill = $("#privacy-pill");
  pill.textContent = s.disclosure || "Ready (nothing sent)";
  pill.dataset.vis = s.visibility || "none";
  if (s.planner) $("#model-planner").textContent = s.planner;
  if (s.decider) $("#model-decider").textContent = s.decider;
  $("#model-stt").textContent = s.stt || "off";
  if (Array.isArray(s.exclusions)) {
    $("#exclusions").replaceChildren(
      ...s.exclusions.map((name) => {
        const li = document.createElement("li");
        li.textContent = `masked: ${name}`;
        return li;
      }),
    );
  }
  if (s.turn) $("#turn-meta").textContent = s.turn;
}

// ---------- live socket ----------

function connectSocket() {
  const url = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws`;
  let ws;
  try { ws = new WebSocket(url); } catch { return; }
  ws.addEventListener("message", (e) => {
    let msg;
    try { msg = JSON.parse(e.data); } catch { return; }
    if (msg.kind === "status") {
      state.status = { ...(state.status || {}), ...msg.data };
      schedule(renderStatus);
    } else if (msg.kind === "command") {
      pushFeed(msg.data);
    } else if (msg.kind === "safety") {
      pushSafety(msg.data.text, msg.data.kind);
    } else if (msg.kind === "clocks") {
      schedule(() => renderClocks(msg.data));
    }
  });
  ws.addEventListener("close", () => setTimeout(connectSocket, 3000));
}

// ---------- replay ----------

async function loadRuns() {
  try {
    const r = await api("/api/runs");
    state.runs = r.runs || [];
    const sel = $("#run-select");
    sel.replaceChildren(
      ...state.runs.map((run) => {
        const o = document.createElement("option");
        o.value = run.id;
        o.textContent = `${run.id} (${run.events} events)`;
        return o;
      }),
    );
    if (state.runs.length) {
      sel.value = state.runs[0].id;
      loadReplay(state.runs[0].id);
    }
  } catch (e) {
    toast(`Could not list runs: ${e.message}`, "error");
  }
}

$("#run-select").addEventListener("change", (e) => loadReplay(e.target.value));

async function loadReplay(id) {
  try {
    state.replay = await api(`/api/replay/${encodeURIComponent(id)}`);
    state.scrubAt = (state.replay.events || []).length;
    renderReplay();
  } catch (e) {
    toast(`Could not load run: ${e.message}`, "error");
  }
}

function renderReplay() {
  const body = $("#replay-body");
  const rp = state.replay;
  if (!rp) return;
  const events = (rp.events || []).slice(0, state.scrubAt);
  body.replaceChildren();

  const scrub = document.createElement("input");
  scrub.type = "range";
  scrub.className = "wf-scrubber";
  scrub.min = "0";
  scrub.max = String((rp.events || []).length);
  scrub.value = String(state.scrubAt);
  scrub.setAttribute("aria-label", "Timeline position");
  scrub.addEventListener("input", (e) => {
    state.scrubAt = Number(e.target.value);
    renderReplay();
  });
  body.append(scrub);

  const list = document.createElement("ul");
  list.className = "wf-timeline";
  for (const ev of events) {
    const li = document.createElement("li");
    li.dataset.kind = ev.kind === "command" ? "command" : ev.kind;
    li.textContent = `#${ev.seq} ${ev.kind}: ${ev.text}`;
    list.append(li);
  }
  body.append(list);

  const clocks = rp.clocks || {};
  if (Object.keys(clocks).length) {
    const wf = document.createElement("div");
    wf.className = "wf-waterfall";
    const max = Math.max(...Object.values(clocks), 1);
    for (const [name, ms] of Object.entries(clocks)) {
      const row = document.createElement("div");
      row.className = "bar-row";
      row.innerHTML = `<span>${name}</span><div class="track"><div class="fill" data-clock="${name}" style="width:${Math.min(100, (ms / max) * 100)}%"></div></div><span class="num">${ms.toFixed(1)} ms</span>`;
      wf.append(row);
    }
    body.append(wf);
  }
}

// ---------- metrics ----------

async function loadMetrics() {
  try {
    const m = await api("/api/metrics");
    const grid = $("#metrics-grid");
    const cards = [
      ["Runs", m.runs],
      ["Commands", m.commands],
      ["Completed", m.done],
      ["Blocked", m.blocked],
      ["Refused", m.refused],
      ["Median TTFA", m.median_ttfa_ms != null ? `${m.median_ttfa_ms.toFixed(0)} ms` : "-"],
      ["p95 TTFA", m.p95_ttfa_ms != null ? `${m.p95_ttfa_ms.toFixed(0)} ms` : "-"],
      ["Hours saved", "-"],
    ];
    grid.replaceChildren(
      ...cards.map(([label, value]) => {
        const d = document.createElement("div");
        d.className = "wf-metric";
        const v = document.createElement("div");
        v.className = "value";
        v.textContent = value == null ? "-" : String(value);
        const l = document.createElement("div");
        l.className = "label";
        l.textContent = label;
        d.append(v, l);
        return d;
      }),
    );
  } catch (e) {
    toast(`Could not load metrics: ${e.message}`, "error");
  }
}

// ---------- compare ----------

async function loadCompare() {
  try {
    const rows = await api("/api/compare");
    const body = $("#compare-body");
    if (!rows.groups || rows.groups.length < 2) {
      body.innerHTML = '<div class="wf-empty-state"><div class="wf-empty-icon" aria-hidden="true"></div>Run the same task with two models and compare them here.</div>';
      return;
    }
    const table = document.createElement("table");
    table.className = "wf-table";
    const head = document.createElement("tr");
    head.innerHTML = "<th>Model</th><th>Runs</th><th>Commands</th><th>Blocked</th><th>Median TTFA</th>";
    table.append(head);
    for (const g of rows.groups) {
      const tr = document.createElement("tr");
      tr.innerHTML = `<td>${g.model}</td><td class="num">${g.runs}</td><td class="num">${g.commands}</td><td class="num">${g.blocked}</td><td class="num">${g.median_ttfa_ms == null ? "-" : g.median_ttfa_ms.toFixed(0) + " ms"}</td>`;
      table.append(tr);
    }
    body.replaceChildren(table);
  } catch (e) {
    toast(`Could not compare: ${e.message}`, "error");
  }
}

// ---------- settings ----------

$("#token-input").value = state.token;
$("#save-token").addEventListener("click", () => {
  state.token = $("#token-input").value.trim();
  localStorage.setItem("windfall_token", state.token);
  toast("Token saved on this PC");
});

$("#save-notes").addEventListener("click", async () => {
  const text = $("#setting-notes").value;
  try {
    await api("/api/notes", { method: "POST", body: { app: state.status?.frontmost || "unknown", text } });
    toast("Notes saved");
  } catch (e) {
    toast(`Could not save notes: ${e.message}`, "error");
  }
});

// ---------- safety confirmation modal ----------

const modal = $("#confirm-modal");
let confirmTimer = 0;
let confirmResolve = null;

function askConfirm({ action, reason, countdown = 30 }) {
  return new Promise((resolve) => {
    confirmResolve = resolve;
    $("#confirm-action").textContent = action;
    $("#confirm-reason").textContent = reason;
    let left = countdown;
    $("#confirm-count").textContent = String(left);
    modal.showModal();
    $("#confirm-run").focus();
    clearInterval(confirmTimer);
    confirmTimer = setInterval(() => {
      left -= 1;
      $("#confirm-count").textContent = String(Math.max(0, left));
      if (left <= 0) answer(false);
    }, 1000);
  });
}
function answer(yes) {
  clearInterval(confirmTimer);
  if (modal.open) modal.close();
  if (confirmResolve) confirmResolve(yes);
  confirmResolve = null;
}
$("#confirm-run").addEventListener("click", () => answer(true));
$("#confirm-cancel").addEventListener("click", () => answer(false));
modal.addEventListener("cancel", (e) => {
  e.preventDefault();
  answer(false);
});
modal.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    answer(true);
  }
});

// ---------- onboarding ----------

const onboarding = $("#onboarding");
const steps = [
  {
    title: "How Windfall acts",
    html: `
      <p>Four modes, one rule: <strong>Esc twice stops everything.</strong></p>
      <ul class="wf-timeline">
        <li><strong>Dry-Run</strong> - shows what it would do, clicks nothing.</li>
        <li><strong>Background</strong> (default) - acts inside the app through accessibility; your pointer stays yours.</li>
        <li><strong>Drive</strong> - real mouse and keyboard, with instant takeover.</li>
        <li><strong>Guide</strong> - explains, points and draws. Never acts.</li>
      </ul>`,
  },
  {
    title: "Pick your brain",
    html: `
      <p>Any model: cloud, local, or none at all.</p>
      <div class="wf-field">
        <label for="wiz-model">Planner model</label>
        <input class="wf-input" id="wiz-model" placeholder="ollama:qwen2.5-vl">
      </div>
      <div class="wf-field">
        <label for="wiz-key">API key (saved in Windows Credential Manager)</label>
        <input class="wf-input" id="wiz-key" type="password" autocomplete="off" placeholder="only for cloud models">
      </div>
      <p class="wf-meta">Detected local servers appear here as chips. No key? The demo runs offline.</p>
      <button class="wf-button" type="button" id="wiz-demo">Try Offline Demo (No Key Needed)</button>`,
  },
  {
    title: "What leaves this PC",
    html: `
      <p>Only what the model you picked needs to see:</p>
      <ul class="wf-timeline">
        <li>Screen frames and the text of the app in use go to <em>your</em> model.</li>
        <li>Password fields are never read. Password managers are masked.</li>
        <li>Private Mode sends one app's windows only - and fails closed.</li>
      </ul>
      <p class="wf-meta">No telemetry. Runs and timings stay on this disk.</p>`,
  },
  {
    title: "Voice and hotkey",
    html: `
      <p>Hold <kbd>Ctrl+Space</kbd> to talk, or type. Voice is optional.</p>
      <div class="wf-field">
        <label for="wiz-ptt">Push-to-talk vs hands-free</label>
        <select class="wf-input" id="wiz-ptt"><option>push-to-talk</option><option>vad</option></select>
      </div>
      <p class="wf-meta">A local Whisper server (loopback only) keeps voice on this PC. Skip for text-only.</p>`,
  },
  {
    title: "Safe first run",
    html: `
      <p>One real dry-run step: Windfall plans on your screen and clicks nothing.</p>
      <button class="wf-button primary" type="button" id="wiz-try">Run the dry-run</button>
      <pre class="wf-mono" id="wiz-output" aria-live="polite"></pre>`,
  },
];

let step = 0;
function renderStep() {
  const s = steps[step];
  $("#onboard-title").textContent = s.title;
  $("#onboard-step").innerHTML = s.html;
  $("#onboard-back").disabled = step === 0;
  $("#onboard-next").textContent = step === steps.length - 1 ? "Finish" : "Next";
  const demo = $("#wiz-demo", $("#onboard-step"));
  if (demo) demo.addEventListener("click", () => { $("#wiz-model").value = "fake:demo"; toast("Offline demo selected"); });
  const tryBtn = $("#wiz-try", $("#onboard-step"));
  if (tryBtn) {
    tryBtn.addEventListener("click", async () => {
      try {
        const out = await api("/api/act", { method: "POST", body: { lines: ["click 200 200"] } });
        $("#wiz-output").textContent = (out.results || []).join("\n");
      } catch (e) {
        $("#wiz-output").textContent = `Could not dry-run: ${e.message}`;
      }
    });
  }
}

$("#onboard-next").addEventListener("click", () => {
  if (step < steps.length - 1) {
    step += 1;
    renderStep();
  } else {
    localStorage.setItem("windfall_onboarded", "1");
    onboarding.close();
    toast("You're ready");
  }
});
$("#onboard-back").addEventListener("click", () => {
  if (step > 0) {
    step -= 1;
    renderStep();
  }
});
$("#onboard-skip").addEventListener("click", () => {
  localStorage.setItem("windfall_onboarded", "1");
  onboarding.close();
});

// ---------- boot ----------

async function boot() {
  const cfg = await api("/api/config").catch(() => null);
  if (cfg) {
    if (cfg.planner) $("#model-planner").textContent = cfg.planner;
    if (cfg.decider) $("#model-decider").textContent = cfg.decider;
    if (cfg.mode) selectMode(cfg.mode);
    if (Array.isArray(cfg.exclude_apps)) {
      $("#exclusions").replaceChildren(
        ...cfg.exclude_apps.map((n) => {
          const li = document.createElement("li");
          li.textContent = `masked: ${n}`;
          return li;
        }),
      );
    }
  }
  await loadStatus();
  connectSocket();
  setInterval(loadStatus, 5000);
  if (!localStorage.getItem("windfall_onboarded")) {
    renderStep();
    onboarding.showModal();
  }
}

boot();

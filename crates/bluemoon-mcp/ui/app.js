// Blue Moon Companion & Studio UI (Canopy Glass). Zero dependencies, zero external requests.
// High-frequency updates are batched into one requestAnimationFrame paint.

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

const params = new URLSearchParams(location.search);
const metaToken = document.querySelector('meta[name="wf-token"]')?.content || "";
const hashMatch = location.hash.match(/(?:^#|&)token=([^&]+)/);
if (hashMatch) {
  localStorage.setItem("bluemoon_token", decodeURIComponent(hashMatch[1]));
  history.replaceState(null, "", location.pathname + location.search);
} else if (metaToken) {
  localStorage.setItem("bluemoon_token", metaToken);
}
const state = {
  token: metaToken || localStorage.getItem("bluemoon_token") || "",
  theme: localStorage.getItem("bluemoon_theme") || "dark",
  view: params.get("view") === "studio" ? "studio" : (params.get("view") === "popover" ? "popover" : (localStorage.getItem("bluemoon_view") || "popover")),
  mode: "drive",
  live: false,
  listening: false,
  status: null,
  chat: [],
  runs: [],
  replay: null,
  scrubAt: 0,
  nowTask: null,
  nowTimer: 0,
  activeTaskId: null,
  finishedTasks: {},
};

const stateGlyphs = {
  idle: "\u25CB",
  listening: "\u25CF",
  thinking: "\u25D4",
  working: "\u25B6",
  paused: "\u275A\u275A",
  error: "!",
  done: "\u2713",
};

// ---------- provider marks (original vector glyphs, not official logos) ----------

const providerMarks = {
  openai: '<path d="M8 1.5 13.5 4.7v6.6L8 14.5 2.5 11.3V4.7Z"/><path d="M8 4.6 11 6.3v3.4L8 11.4 5 9.7V6.3Z"/>',
  anthropic: '<path d="M3 13 8 3l5 10"/><path d="M5 10h6"/>',
  gemini: '<path d="M8 1.5c.9 3.6 2.9 5.6 6.5 6.5-3.6.9-5.6 2.9-6.5 6.5-.9-3.6-2.9-5.6-6.5-6.5C5.1 7.1 7.1 5.1 8 1.5Z"/>',
  openrouter: '<circle cx="8" cy="8" r="6"/><path d="M2 8h12M8 2v12"/>',
  ollama: '<rect x="2.5" y="3.5" width="11" height="3.4" rx="1.7"/><rect x="2.5" y="9.1" width="11" height="3.4" rx="1.7"/>',
  lmstudio: '<path d="M8 1.5 14 5v6l-6 3.5L2 11V5Z"/><path d="M2 5l6 3.5L14 5M8 8.5v6"/>',
  deepseek: '<path d="M2 10.5c2.6 2.8 5.8 2.6 8.2-.2 1.7-2 2.6-1.2 3.8-2.3"/><circle cx="5.2" cy="6.2" r="1"/>',
  groq: '<path d="M12.6 4.4A5.4 5.4 0 1 0 13.4 8H8.4"/>',
  xai: '<path d="M3 13 13 3M3 3l10 10"/>',
  qwen: '<circle cx="8" cy="8" r="6"/><path d="M9.6 9.6 13 13"/>',
  mistral: '<path d="M2 12.5h12M4 8.5h8M6 4.5h4"/>',
  "llama-cpp": '<path d="M8 2 14 13H2Z"/>',
  vllm: '<path d="M9 1 3 9h4l-1 6 6-8H8Z"/>',
  jan: '<rect x="2.5" y="2.5" width="11" height="11" rx="3"/><path d="M9.5 5v4.4a2.1 2.1 0 0 1-4.2 0"/>',
  koboldcpp: '<path d="M8 1.5 14.5 8 8 14.5 1.5 8Z"/><path d="M8 5v6"/>',
  gpt4all: '<circle cx="8" cy="8" r="6"/><circle cx="6" cy="6" r=".9"/><circle cx="10" cy="6" r=".9"/><circle cx="6" cy="10" r=".9"/><circle cx="10" cy="10" r=".9"/>',
  "foundry-local": '<rect x="2.5" y="2.5" width="11" height="11" rx="2"/><circle cx="8" cy="8" r="2"/>',
  anythingllm: '<path d="M2.5 3.5h11v7h-5.5L4.5 13v-2.5h-2Z"/>',
  "whisper-local": '<rect x="6" y="2" width="4" height="8" rx="2"/><path d="M4 8a4 4 0 0 0 8 0M8 12v2"/>',
  native: '<path d="M2 3.6 7.4 2.8v5H2Zm0 5h5.4v5L2 12.6Zm6.6-6L14 1.8v6H8.6Zm0 6H14v6l-5.4-1Z"/>',
  headroom: '<path d="M2 11h12M4 7.5h8M6 4h4"/><path d="M5 14h6"/>',
  vercel: '<path d="M8 2.5 14.5 13.5h-13Z"/>',
  "opencode-zen": '<circle cx="8" cy="8" r="6"/><path d="M5.2 8h5.6"/>',
  default: '<circle cx="8" cy="8" r="3"/>',
};

function providerKey(spec) {
  const raw = String(spec || "").trim().toLowerCase();
  if (!raw || raw === "off") return "";
  const prefix = raw.split(":")[0];
  if (prefix === "google") return "gemini";
  if (prefix === "opencode" || prefix === "opencode-zen") return "opencode-zen";
  if (prefix === "windows" || prefix === "sapi") return "native";
  return prefix;
}

function providerMark(spec) {
  const key = providerKey(spec);
  if (!key) return "";
  const body = providerMarks[key] || providerMarks.default;
  return `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;
}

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

// ---------- glass specular pointer refraction ----------

if (!window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches) {
  let pendingGlass = null;
  document.addEventListener(
    "pointermove",
    (e) => {
      const card = e.target.closest?.(".wf-glass-panel, .wf-glass-hero");
      if (!card) return;
      pendingGlass = { card, x: e.clientX, y: e.clientY };
      schedule(() => {
        if (!pendingGlass) return;
        const { card: target, x, y } = pendingGlass;
        pendingGlass = null;
        const r = target.getBoundingClientRect();
        target.style.setProperty("--mx", `${(x - r.left).toFixed(0)}px`);
        target.style.setProperty("--my", `${(y - r.top).toFixed(0)}px`);
      });
    },
    { passive: true },
  );
}

// ---------- top-layer dialog exit fallback ----------

let supportsDisplayTransition;
function canTransitionDisplay() {
  if (supportsDisplayTransition !== undefined) return supportsDisplayTransition;
  if (!window.CSS?.supports?.("transition-behavior", "allow-discrete") || !document.body) {
    return false;
  }
  const probe = document.createElement("div");
  probe.style.cssText = "transition: display 1s allow-discrete !important; display: block;";
  document.body.appendChild(probe);
  getComputedStyle(probe).display;
  probe.style.display = "none";
  supportsDisplayTransition = getComputedStyle(probe).display === "block";
  probe.remove();
  return supportsDisplayTransition;
}

function supportsTopLayerExit() {
  return Boolean(window.CSS?.supports?.("overlay", "auto")) && canTransitionDisplay();
}

async function closeTopLayer(element) {
  if (!element.open) return;
  if (!supportsTopLayerExit()) {
    element.setAttribute("data-closing", "");
    const animations = element.getAnimations?.({ subtree: true }) || [];
    if (animations.length > 0) {
      await Promise.race([
        Promise.allSettled(animations.map((a) => a.finished)),
        new Promise((r) => setTimeout(r, 400)),
      ]);
    }
    if (!element.hasAttribute("data-closing")) return;
    element.removeAttribute("data-closing");
  }
  element.close();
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

// ---------- theme & view ----------

function applyTheme() {
  const root = document.documentElement;
  if (state.theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", state.theme);
}
applyTheme();

function applyView() {
  document.documentElement.dataset.view = state.view;
  $("#view-toggle").textContent = state.view === "popover" ? "Studio" : "Popover";
}
applyView();

$("#view-toggle").addEventListener("click", () => {
  state.view = state.view === "popover" ? "studio" : "popover";
  localStorage.setItem("bluemoon_view", state.view);
  applyView();
  if (state.view === "studio") showTab("overview");
});

$("#open-studio-link").addEventListener("click", () => {
  state.view = "studio";
  localStorage.setItem("bluemoon_view", "studio");
  applyView();
});

$("#open-settings-link").addEventListener("click", () => {
  state.view = "studio";
  applyView();
  showTab("settings");
});

$("#recent-see-all").addEventListener("click", () => {
  state.view = "studio";
  applyView();
  showTab("replay");
});

$("#theme-toggle").addEventListener("click", () => {
  state.theme = state.theme === "dark" ? "light" : state.theme === "light" ? "system" : "dark";
  localStorage.setItem("bluemoon_theme", state.theme);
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
  if (name === "settings") { loadApps(); loadVoice(); }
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
  "dry-run": "Preview only: shows what it would do without clicking.",
  background: "Works silently inside background apps while your mouse stays free.",
  drive: "Full control: opens apps, clicks, and types for you. Press Esc twice to stop.",
  guide: "Highlights what to click next without acting on its own.",
};
const modeLabels = { "dry-run": "Preview", background: "Background", drive: "Control", guide: "Show me" };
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
  const tag = $("#skydive-mode-tag");
  if (tag) tag.textContent = modeLabels[mode] || mode;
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

// ---------- live switch, private 1-app & mic ----------

function paintLiveToggle(on) {
  state.live = Boolean(on);
  $("#live-toggle").setAttribute("aria-checked", String(state.live));
  $("#live-dot").dataset.on = String(state.live);
  const liveModel = state.status?.live;
  $("#live-sub").textContent = state.live
    ? (liveModel ? `Live active: ${liveModel} (speak or type to steer)` : "Hands-free listening active")
    : (liveModel ? `Ready: ${liveModel}` : "Always-listening voice + screen + spoken replies");
}

function paintDictation(mode) {
  for (const b of document.querySelectorAll("[data-dictation]")) {
    b.setAttribute("aria-pressed", String(b.dataset.dictation === mode));
  }
}

for (const b of document.querySelectorAll("[data-dictation]")) {
  b.addEventListener("click", async () => {
    const mode = b.getAttribute("aria-pressed") === "true" ? "off" : b.dataset.dictation;
    try {
      const r = await api("/api/dictation", { method: "POST", body: { mode } });
      paintDictation(r.mode);
    } catch (e) {
      toast(e.message, "error");
    }
  });
}

$("#drawer-toggle")?.addEventListener("click", () => {
  const dr = $("#skydive-drawer");
  const btn = $("#drawer-toggle");
  const open = dr.hidden;
  dr.hidden = !open;
  btn.setAttribute("aria-expanded", String(open));
});

$("#chat-clear-btn")?.addEventListener("click", async () => {
  try {
    await api("/api/chat/clear", { method: "POST", body: {} });
    state.chat = [];
    state.nowTask = null;
    renderNow();
    renderChat();
    toast("New conversation");
  } catch (e) {
    toast(e.message, "error");
  }
});

function renderChat() {
  const thread = $("#chat-thread");
  const empty = $("#chat-empty");
  if (!thread || !empty) return;
  const items = Array.isArray(state.chat) ? state.chat : [];
  empty.hidden = items.length > 0 || Boolean(state.nowTask);
  thread.replaceChildren(
    ...items.map((m) => {
      const div = document.createElement("div");
      div.className = `wf-bubble ${m.role === "user" ? "user" : "assistant"}`;
      div.textContent = m.text || "";
      return div;
    }),
  );
  const stage = $("#chat-stage");
  if (stage) stage.scrollTop = stage.scrollHeight;
}

$("#live-toggle").addEventListener("click", async () => {
  const want = !state.live;
  try {
    if (want) {
      const r = await api("/api/live/start", { method: "POST", body: { mode: state.mode } });
      paintLiveToggle(true);
      toast(r.message || "Live voice+screen started");
      pushFeed({ kind: "ran", text: r.message || "live started" });
    } else {
      const r = await api("/api/live/stop", { method: "POST", body: {} });
      paintLiveToggle(false);
      toast(r.message || "Live session stopped");
      pushFeed({ kind: "blocked", text: "live stopped" });
    }
    setTimeout(loadStatus, 400);
  } catch (e) {
    paintLiveToggle(false);
    toast(e.message, "error");
  }
});

async function loadWindows() {
  const sel = $("#private-app-select");
  if (!sel) return;
  try {
    const r = await api("/api/windows");
    const current = r.private_app || "";
    const apps = Array.isArray(r.apps) ? r.apps : [];
    const opts = [document.createElement("option")];
    opts[0].value = "";
    opts[0].textContent = "Whole screen (default)";
    for (const app of apps) {
      const o = document.createElement("option");
      o.value = app;
      o.textContent = `Only ${app}`;
      opts.push(o);
    }
    if (current && !apps.some((a) => a.toLowerCase() === current.toLowerCase())) {
      const o = document.createElement("option");
      o.value = current;
      o.textContent = `Only ${current}`;
      opts.push(o);
    }
    sel.replaceChildren(...opts);
    sel.value = current;
  } catch { /* ignore */ }
}

$("#planner-select")?.addEventListener("change", async (e) => {
  const planner = e.target.value;
  if (!planner) return;
  try {
    const r = await api("/api/model", { method: "POST", body: { planner } });
    toast(r.message || `Model: ${planner}`);
    setTimeout(loadStatus, 250);
  } catch (err) {
    toast(err.message, "error");
  }
});

$("#private-app-select")?.addEventListener("change", async (e) => {
  const app = e.target.value || null;
  try {
    const r = await api("/api/private", { method: "POST", body: { app } });
    toast(r.message || (app ? `Private: only ${app}` : "Whole screen access"));
    setTimeout(loadStatus, 300);
  } catch (err) {
    toast(err.message, "error");
  }
});

document.addEventListener("keydown", (e) => {
  if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "d") {
    e.preventDefault();
    if (document.activeElement === $("#ask-input")) {
      $("#mic-btn").click();
    } else {
      $("#ask-input").focus();
      toast("Typing mode");
    }
  }
});

let micBusy = false;
$("#mic-btn").addEventListener("click", async () => {
  if (micBusy) return;
  micBusy = true;
  state.listening = true;
  const btn = $("#mic-btn");
  btn.setAttribute("aria-pressed", "true");
  $("#status-badge").dataset.state = "listening";
  $("#status-glyph").textContent = stateGlyphs.listening;
  $("#status-text").textContent = "Listening...";
  toast("Listening... speak now");
  try {
    const r = await api("/api/voice", {
      method: "POST",
      body: { max_seconds: 10, auto_run: true, mode: state.mode },
    });
    if (r.transcript) {
      $("#ask-input").value = "";
      startNow(r.transcript, r.task_id || null);
      pushFeed({ kind: "ran", text: `voice: "${r.transcript}"` });
      toast(`Heard: "${r.transcript}"`);
      setTimeout(loadStatus, 600);
    }
  } catch (e) {
    pushFeed({ kind: "blocked", text: e.message });
    toast(e.message, "error");
  } finally {
    micBusy = false;
    state.listening = false;
    btn.setAttribute("aria-pressed", "false");
    schedule(renderStatus);
  }
});

// ---------- stop ----------

async function stopAll() {
  try {
    await api("/api/stop", { method: "POST", body: {} });
    if (state.nowTask) {
      state.nowTask.steps.push({ kind: "blocked", text: "Stopped by user" });
      renderNow();
    }
    toast("Stopped");
  } catch (e) {
    toast(`Could not stop: ${e.message}`, "error");
  }
}
$("#stop-btn").addEventListener("click", stopAll);
$("#now-stop").addEventListener("click", stopAll);

// ---------- ask & Now live timeline ----------

function startNow(title, taskId = null) {
  state.activeTaskId = taskId;
  state.nowTask = { title, started: Date.now(), steps: [{ kind: "command", text: `Running: ${title}` }] };
  clearInterval(state.nowTimer);
  state.nowTimer = setInterval(updateElapsed, 500);
  renderNow();
}

function updateElapsed() {
  if (!state.nowTask) return;
  const s = Math.floor((Date.now() - state.nowTask.started) / 1000);
  $("#now-elapsed").textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function renderNow() {
  const card = $("#now-card");
  const stopBtn = $("#now-stop");
  if (!state.nowTask) {
    card.hidden = true;
    if (stopBtn) stopBtn.hidden = !state.live;
    return;
  }
  card.hidden = false;
  if (stopBtn) stopBtn.hidden = false;
  $("#now-title").textContent = state.nowTask.title;
  updateElapsed();
  const ul = $("#now-steps");
  ul.replaceChildren(
    ...state.nowTask.steps.slice(-5).map((st) => {
      const li = document.createElement("li");
      li.dataset.kind = st.kind || "command";
      li.textContent = st.text;
      return li;
    }),
  );
  renderChat();
}

function hasActiveSession() {
  if (state.live) return true;
  const tasks = state.status?.tasks;
  return Array.isArray(tasks) && tasks.some((t) => t.status === "running");
}

async function submitTask(text) {
  if (!text) return;
  try {
    if (hasActiveSession()) {
      const r = await api("/api/steer", { method: "POST", body: { text } });
      toast(r.message || "Steered active session");
      pushFeed({ kind: "ran", text: `steer: ${text}` });
      return;
    }
    startNow(text);
    const r = await api("/api/task", { method: "POST", body: { text, mode: state.mode } });
    if (r.id) state.activeTaskId = r.id;
    toast(r.message || "Task started");
    pushFeed({ kind: "ran", text: `task: ${text}` });
    setTimeout(loadStatus, 600);
    loadRecent();
  } catch (err) {
    if (state.nowTask) {
      state.nowTask.steps.push({ kind: "blocked", text: err.message });
      renderNow();
    }
    toast(`Could not start: ${err.message}`, "error");
  }
}

$("#ask-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const text = $("#ask-input").value.trim();
  if (!text) return;
  $("#ask-input").value = "";
  await submitTask(text);
});

$$(".wf-instant-chip").forEach((chip) => {
  chip.addEventListener("click", async () => {
    if (chip.dataset.mode && chip.dataset.mode !== state.mode) {
      selectMode(chip.dataset.mode);
      await saveMode(chip.dataset.mode);
    }
    submitTask(chip.dataset.instant || chip.textContent.trim());
  });
});

// ---------- Answer card ----------

function showAnswer(text) {
  $("#answer-body").textContent = text;
  $("#answer-card").hidden = false;
}
$("#answer-dismiss").addEventListener("click", () => { $("#answer-card").hidden = true; });
$("#answer-copy").addEventListener("click", async () => {
  const text = $("#answer-body").textContent;
  try {
    await navigator.clipboard.writeText(text);
    toast("Copied");
  } catch {
    toast("Clipboard unavailable", "error");
  }
});
$("#answer-insert").addEventListener("click", async () => {
  const text = $("#answer-body").textContent;
  if (!text) return;
  try {
    await api("/api/act", { method: "POST", body: { lines: [`type ${JSON.stringify(text)}`] } });
    toast("Insert sent through safety gate");
  } catch (e) {
    toast(`Could not insert: ${e.message}`, "error");
  }
});

// ---------- feed ----------

const feedItems = [];
function pushFeed(item) {
  feedItems.unshift({ ...item, at: Date.now() });
  while (feedItems.length > 40) feedItems.pop();
  if (state.nowTask && item && item.text) {
    state.nowTask.steps.push({ kind: item.kind === "blocked" ? "blocked" : "command", text: item.text });
    schedule(renderNow);
  }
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
    if (num) num.textContent = ms >= 1 ? `${ms.toFixed(0)} ms` : `${(ms * 1000).toFixed(0)} us`;
  }
  const pill = $("#speed-pill");
  if (pill && clocks && typeof clocks.observe === "number" && typeof clocks.infer === "number") {
    const ttfa = clocks.observe + clocks.infer;
    pill.hidden = false;
    if (ttfa <= 0.1) {
      pill.textContent = "0ms instant";
      pill.dataset.fast = "true";
    } else if (ttfa < 1000) {
      pill.textContent = `${ttfa.toFixed(0)}ms`;
      pill.dataset.fast = "true";
    } else {
      pill.textContent = `${(ttfa / 1000).toFixed(1)}s`;
      pill.dataset.fast = "false";
    }
  }
}

// ---------- live vision peek ----------

let peekTimer = 0;
async function refreshPeek() {
  const card = $("#peek-card");
  if (!card || card.hidden) return;
  try {
    const f = await api("/api/frame");
    if (f.jpeg_b64) {
      $("#peek-img").src = `data:image/jpeg;base64,${f.jpeg_b64}`;
      const scope = f.private_app ? `Private: ${f.private_app}` : "Whole screen";
      $("#peek-meta").textContent = `${scope} · ${f.width || 0}x${f.height || 0} · ${f.elements_count || 0} UI`;
    } else {
      $("#peek-meta").textContent = "No frame captured";
    }
  } catch (e) {
    $("#peek-meta").textContent = e.message || "Capture unavailable";
  }
}

$("#peek-toggle")?.addEventListener("click", () => {
  const card = $("#peek-card");
  const btn = $("#peek-toggle");
  const open = card.hidden;
  card.hidden = !open;
  btn.setAttribute("aria-expanded", String(open));
  clearInterval(peekTimer);
  if (open) {
    refreshPeek();
    peekTimer = setInterval(refreshPeek, 3500);
  }
});

$("#peek-refresh")?.addEventListener("click", refreshPeek);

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

function escapeHtml(text) {
  return String(text).replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[c]));
}

// Fill the model picker with the models running on this PC, and show which
// local apps answered as chips with their marks.
async function loadLocalModels() {
  const ps = $("#planner-select");
  const chips = $("#local-model-chips");
  let models = [];
  try {
    const r = await api("/api/local-models");
    models = Array.isArray(r.models) ? r.models : [];
  } catch {
    return;
  }
  const old = $("#local-models-group");
  if (old) old.remove();
  if (!models.length) {
    if (chips) chips.innerHTML = "";
    return;
  }
  if (ps) {
    const group = document.createElement("optgroup");
    group.label = "On this PC";
    group.id = "local-models-group";
    for (const m of models) {
      if ([...ps.options].some((o) => o.value === m.spec)) continue;
      const opt = document.createElement("option");
      opt.value = m.spec;
      opt.textContent = `${m.server_name}: ${m.model}`;
      group.appendChild(opt);
    }
    if (group.children.length) ps.appendChild(group);
  }
  if (chips) {
    const servers = new Map();
    for (const m of models) {
      const entry = servers.get(m.server_id) || { name: m.server_name, count: 0 };
      entry.count += 1;
      servers.set(m.server_id, entry);
    }
    chips.innerHTML = [...servers.entries()]
      .map(([id, srv]) =>
        `<span class="wf-chip">${providerMark(id)}<span>${escapeHtml(srv.name)}</span><b>${srv.count}</b></span>`)
      .join("");
  }
}

function renderStatus() {
  const s = state.status || {};
  const badge = $("#status-badge");
  const st = state.listening ? "listening" : (s.state || "idle");
  badge.dataset.state = st;
  $("#status-glyph").textContent = stateGlyphs[st] || stateGlyphs.idle;
  const labelText = state.listening ? "Listening..." : (s.label || "Ready");
  $("#status-text").textContent = labelText;
  const orb = $("#skydive-orb");
  if (orb) orb.dataset.state = st;
  const skLabel = $("#skydive-state-label");
  if (skLabel) skLabel.textContent = labelText;
  const stopBtn = $("#now-stop");
  if (stopBtn) stopBtn.hidden = !(st === "working" || st === "listening" || state.live);
  if (Array.isArray(s.chat)) {
    state.chat = s.chat;
    renderChat();
  }

  paintDictation(s.dictation || "off");

  const pill = $("#privacy-pill");
  pill.textContent = s.disclosure || "Ready (nothing sent)";
  pill.dataset.vis = s.visibility || "none";
  if (s.planner) {
    $("#model-planner").textContent = s.planner;
    const ps = $("#planner-select");
    if (ps) {
      if (![...ps.options].some((o) => o.value === s.planner)) {
        const opt = document.createElement("option");
        opt.value = s.planner;
        opt.textContent = s.planner;
        ps.prepend(opt);
      }
      ps.value = s.planner;
    }
  }
  if (s.decider) $("#model-decider").textContent = s.decider;
  $("#model-stt").textContent = s.stt || "native";
  $("#model-live").textContent = s.live || "off";
  for (const [iconId, spec] of [
    ["icon-planner", s.planner],
    ["icon-decider", s.decider],
    ["icon-stt", s.stt || "native"],
    ["icon-live", s.live || ""],
  ]) {
    const icon = $(`#${iconId}`);
    if (icon) icon.innerHTML = providerMark(spec);
  }
  if (typeof s.live_active === "boolean") {
    paintLiveToggle(s.live_active);
  } else if (s.live && !state.live) {
    $("#live-sub").textContent = `Ready: ${s.live}`;
  }
  const privSel = $("#private-app-select");
  if (privSel && typeof s.private_app !== "undefined") {
    privSel.value = s.private_app || "";
  }
  if (Array.isArray(s.tasks) && state.activeTaskId != null) {
    const active = s.tasks.find((t) => t.id === state.activeTaskId);
    if (active && active.status !== "running" && !state.finishedTasks[active.id]) {
      state.finishedTasks[active.id] = true;
      clearInterval(state.nowTimer);
      const msg = active.summary || active.status;
      if (state.nowTask) {
        state.nowTask = null;
        renderNow();
      }
      pushFeed({ kind: active.status === "done" ? "ran" : "blocked", text: `${active.status}: ${msg}` });
      if (msg && state.view === "studio") showAnswer(msg);
      loadRecent();
    }
  }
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
    } else if (msg.kind === "answer" && msg.data?.text) {
      if (state.view === "studio") showAnswer(msg.data.text);
    } else if (msg.kind === "chat" && msg.data?.text) {
      state.chat = [...(state.chat || []), msg.data].slice(-24);
      schedule(renderChat);
    } else if (msg.kind === "clocks") {
      schedule(() => renderClocks(msg.data));
    }
  });
  ws.addEventListener("close", () => setTimeout(connectSocket, 3000));
}

// ---------- recent & replay ----------

async function loadRecent() {
  try {
    const r = await api("/api/runs");
    state.runs = r.runs || [];
    const ul = $("#recent-list");
    if (!state.runs.length) {
      ul.innerHTML = '<li class="wf-meta">Nothing yet. Ask for something above.</li>';
      return;
    }
    ul.replaceChildren(
      ...state.runs.slice(0, 4).map((run) => {
        const li = document.createElement("li");
        const btn = document.createElement("button");
        btn.type = "button";
        const name = document.createElement("span");
        name.textContent = run.id;
        const meta = document.createElement("span");
        meta.className = "wf-meta wf-mono";
        meta.textContent = `${run.events} ev`;
        btn.append(name, meta);
        btn.addEventListener("click", () => {
          state.view = "studio";
          applyView();
          showTab("replay");
          loadReplay(run.id);
        });
        li.append(btn);
        return li;
      }),
    );
  } catch { /* offline / initial load */ }
}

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
  localStorage.setItem("bluemoon_token", state.token);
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

// Save stays off until the form shows the saved values.
async function loadVoice() {
  try {
    const v = await api("/api/voice/settings");
    $("#voice-mic").value = v.microphone;
    $("#voice-language").value = v.language;
    $("#voice-guard").checked = v.guard_played_audio;
    $("#voice-pointer-mode").value = v.pointer_tolerance_mode;
    $("#voice-pointer-px").value = v.pointer_tolerance_px;
    $("#save-voice").disabled = false;
  } catch (e) {
    $("#save-voice").disabled = true;
    $("#voice-note").textContent = `Could not read the voice settings: ${e.message}`;
  }
}

$("#voice-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const body = {
    microphone: $("#voice-mic").value.trim(),
    language: $("#voice-language").value.trim(),
    guard_played_audio: $("#voice-guard").checked,
    pointer_tolerance_mode: $("#voice-pointer-mode").value,
    pointer_tolerance_px: Number($("#voice-pointer-px").value),
  };
  try {
    await api("/api/voice/settings", { method: "POST", body });
    $("#voice-note").textContent = "Saved. Restart Blue Moon to use the new settings.";
    toast("Voice settings saved");
  } catch (e) {
    toast(`Could not save the voice settings: ${e.message}`, "error");
  }
});

async function loadApps() {
  try {
    const data = await api("/api/apps");
    if (data.hardware) {
      const h = data.hardware;
      $("#hardware-summary").textContent = `${h.tier} (${h.arch}, ${h.cpu_cores} cores, ${(h.total_ram_mb / 1024).toFixed(1)} GB RAM, ${h.tuning.fps} fps / ${h.tuning.max_edge} px)`;
    }
    const statusRes = await api("/api/status").catch(() => null);
    if (statusRes && $("#byom-roles-summary")) {
      const roles = [
        `planner: ${statusRes.planner}`,
        `decider: ${statusRes.decider}`,
        statusRes.grounder ? `grounder: ${statusRes.grounder}` : null,
        statusRes.pointer ? `pointer: ${statusRes.pointer}` : null,
        `stt: ${statusRes.stt || "native"}`,
        `live: ${statusRes.live || "off"}`,
      ].filter(Boolean);
      $("#byom-roles-summary").textContent = roles.join(" · ");
    }
    const speechRes = await api("/api/speech").catch(() => null);
    if (speechRes && $("#speech-summary")) {
      const ns = speechRes.native_stt?.available
        ? `Windows SAPI STT ready (${speechRes.native_stt.recognizer})`
        : `Windows SAPI STT: ${speechRes.native_stt?.reason || "unavailable"}`;
      const vc = Array.isArray(speechRes.voices) ? speechRes.voices.length : 0;
      const lm = Array.isArray(speechRes.local_models)
        ? speechRes.local_models.filter((m) => m.installed).length
        : 0;
      $("#speech-summary").textContent = `${ns} · ${vc} offline TTS voice(s) · ${lm}/4 local ONNX speech models installed`;
    }
    const apps = $("#apps-list");
    apps.replaceChildren(
      ...(data.clients || []).map((c) => {
        const li = document.createElement("li");
        li.className = "wf-app-row";
        const left = document.createElement("div");
        const title = document.createElement("div");
        title.textContent = c.display_name;
        const sub = document.createElement("div");
        sub.className = "wf-meta";
        sub.textContent = c.connected ? "Connected (MCP)" : (c.detected ? "Installed" : "Not installed");
        left.append(title, sub);
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = c.connected ? "wf-button ghost" : "wf-button";
        btn.textContent = c.connected ? "Synced" : "Connect";
        btn.addEventListener("click", async () => {
          try {
            const res = await api("/api/connect", { method: "POST", body: { client: c.id } });
            toast(res.outcome?.message || `Connected ${c.display_name}`);
            loadApps();
          } catch (e) {
            toast(`Connect failed: ${e.message}`, "error");
          }
        });
        li.append(left, btn);
        return li;
      }),
    );
    const running = (data.local_servers || []).filter((s) => s.running);
    const servers = $("#servers-list");
    if (!running.length) {
      servers.innerHTML = '<li class="wf-meta">No local inference servers detected on localhost right now.</li>';
    } else {
      servers.replaceChildren(
        ...running.map((s) => {
          const li = document.createElement("li");
          li.className = "wf-app-row";
          li.innerHTML = `<span>${s.display_name}</span><code class="wf-meta">${s.example_spec}</code>`;
          return li;
        }),
      );
    }
  } catch { /* ignore if offline */ }
}
$("#refresh-apps").addEventListener("click", loadApps);

// ---------- safety ConfirmPill modal (hover pauses countdown) ----------

const modal = $("#confirm-modal");
let confirmTimer = 0;
let confirmResolve = null;
let confirmHover = false;
const RING_LEN = 81.68;

modal.addEventListener("mouseenter", () => { confirmHover = true; });
modal.addEventListener("mouseleave", () => { confirmHover = false; });

function askConfirm({ action, reason, countdown = 30 }) {
  return new Promise((resolve) => {
    confirmResolve = resolve;
    confirmHover = false;
    $("#confirm-action").textContent = action;
    $("#confirm-reason").textContent = reason;
    const total = Math.max(1, countdown);
    let left = total;
    const paintRing = () => {
      const n = String(Math.max(0, left));
      $("#confirm-count").textContent = n;
      $("#confirm-ring-num").textContent = n;
      $("#confirm-ring").style.strokeDashoffset = String(RING_LEN * (1 - left / total));
    };
    paintRing();
    modal.showModal();
    $("#confirm-run").focus();
    clearInterval(confirmTimer);
    confirmTimer = setInterval(() => {
      if (confirmHover) return;
      left -= 1;
      paintRing();
      if (left <= 0) answer(false);
    }, 1000);
  });
}
function answer(yes) {
  clearInterval(confirmTimer);
  closeTopLayer(modal);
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

// ---------- 7-step Freefall onboarding (Share & Permissions gates) ----------

const onboarding = $("#onboarding");
let consentAccepted = false;
const steps = [
  {
    title: "Blue Moon",
    nextLabel: "Get started",
    skippable: false,
    html: `<p class="wf-copy">Say what you want done. Blue Moon sees your screen and acts in your apps.</p><p class="wf-meta">Seven short steps. Change anything later in Settings.</p>`,
  },
  {
    title: "Pick a model",
    nextLabel: "Continue",
    skippable: true,
    html: `
      <p class="wf-copy">Any model: cloud, local Ollama/LM Studio, or offline Demo.</p>
      <div class="wf-field">
        <label for="wiz-model">Planner or Live model</label>
        <input class="wf-input" id="wiz-model" placeholder="ollama:qwen2.5-vl or gemini-live:gemini-2.5-flash">
      </div>
      <div class="wf-field">
        <label for="wiz-key">API key (Credential Manager / env)</label>
        <input class="wf-input" id="wiz-key" type="password" autocomplete="off" placeholder="only for cloud models">
      </div>
      <button class="wf-button" type="button" id="wiz-demo">Use Demo Model (Offline)</button>`,
  },
  {
    title: "What leaves this PC",
    nextLabel: "I understand",
    skippable: false,
    gate: "share",
    html: `
      <p class="wf-copy">Nothing is sent before you confirm below:</p>
      <ul class="wf-timeline">
        <li>Screen frames and the foreground element table go only to <em>your</em> chosen model.</li>
        <li>Password fields are never read, and password managers are masked.</li>
        <li>Logs and six-clock timings stay in JSONL on this disk.</li>
      </ul>
      <label class="wf-row" style="margin-top: var(--space-3); cursor: pointer;">
        <input type="checkbox" id="wiz-consent">
        <span>I understand what is sent and to whom</span>
      </label>`,
  },
  {
    title: "Windows permissions",
    nextLabel: "Continue",
    skippable: false,
    html: `
      <p class="wf-copy">Blue Moon uses Windows Graphics Capture, UI Automation, and a listen-only hook for Esc-twice.</p>
      <p class="wf-meta">Run <code>bluemoon doctor</code> in a terminal at any time to verify capture and audio devices.</p>`,
  },
  {
    title: "Voice & Live",
    nextLabel: "Continue",
    skippable: true,
    html: `
      <p class="wf-copy">Hold <kbd class="wf-keycap">Ctrl+Shift+Space</kbd> from any app, or run <code>bluemoon run --live</code> for WebSocket streaming.</p>
      <div class="wf-field">
        <label for="wiz-ptt">Voice mode</label>
        <select class="wf-input" id="wiz-ptt"><option>push-to-talk</option><option>whisper-local (loopback only)</option></select>
      </div>`,
  },
  {
    title: "Four modes",
    nextLabel: "Continue",
    skippable: true,
    html: `
      <ul class="wf-timeline">
        <li><strong>Dry-run</strong>: shows what it would do, clicks nothing.</li>
        <li><strong>Background</strong>: acts through UI Automation while your pointer stays put.</li>
        <li><strong>Drive</strong>: uses real mouse and keyboard; move to take over.</li>
        <li><strong>Guide</strong>: explains, points and draws; never acts.</li>
      </ul>`,
  },
  {
    title: "Safe first try",
    nextLabel: "Done",
    skippable: false,
    html: `
      <p class="wf-copy">Run one dry-run check: Blue Moon plans on your screen and touches nothing.</p>
      <button class="wf-button primary" type="button" id="wiz-try">Run dry-run</button>
      <pre class="wf-mono" id="wiz-output" aria-live="polite"></pre>`,
  },
];

let step = 0;
function renderStep() {
  const s = steps[step];
  $("#onboard-pos").textContent = `Step ${step + 1} of ${steps.length}`;
  $("#onboard-title").textContent = s.title;
  $("#onboard-step").innerHTML = s.html;
  $("#onboard-back").disabled = step === 0;
  $("#onboard-skip").hidden = !s.skippable;
  $("#onboard-next").textContent = s.nextLabel;
  $("#onboard-next").disabled = s.gate === "share" && !consentAccepted;

  const consent = $("#wiz-consent", $("#onboard-step"));
  if (consent) {
    consent.checked = consentAccepted;
    consent.addEventListener("change", () => {
      consentAccepted = consent.checked;
      $("#onboard-next").disabled = !consentAccepted;
    });
  }
  const demo = $("#wiz-demo", $("#onboard-step"));
  if (demo) demo.addEventListener("click", () => { $("#wiz-model").value = "fake:demo"; toast("Demo model selected"); });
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
  if (steps[step].gate === "share" && !consentAccepted) return;
  if (step < steps.length - 1) {
    step += 1;
    renderStep();
  } else {
    localStorage.setItem("bluemoon_onboarded", "1");
    closeTopLayer(onboarding);
    toast("Ready");
  }
});
$("#onboard-back").addEventListener("click", () => {
  if (step > 0) {
    step -= 1;
    renderStep();
  }
});
$("#onboard-skip").addEventListener("click", () => {
  const gateIdx = steps.findIndex((s, i) => i > step && s.gate === "share");
  step = gateIdx >= 0 ? gateIdx : steps.length - 1;
  renderStep();
});
onboarding.addEventListener("cancel", (e) => {
  e.preventDefault();
  closeTopLayer(onboarding);
});

// ---------- boot ----------

async function boot() {
  const cfg = await api("/api/config").catch(() => null);
  if (cfg) {
    if (cfg.planner) $("#model-planner").textContent = cfg.planner;
    if (cfg.decider) $("#model-decider").textContent = cfg.decider;
    if (cfg.stt) $("#model-stt").textContent = cfg.stt;
    if (cfg.live) {
      $("#model-live").textContent = cfg.live;
      $("#live-sub").textContent = `Ready: ${cfg.live}`;
    }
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
  await Promise.all([loadStatus(), loadRecent(), loadWindows(), loadLocalModels()]);
  connectSocket();
  setInterval(loadStatus, 5000);
  setInterval(loadWindows, 12000);
  if (!localStorage.getItem("bluemoon_onboarded") && state.view !== "popover") {
    renderStep();
    onboarding.showModal();
  }
}

boot();

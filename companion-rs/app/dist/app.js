// The settings window. Everything that comes from the companion is written with textContent
// (see h() below): nothing is ever parsed as HTML. The window talks to the companion only
// through the fixed commands listed in capabilities/settings.json; it never sees a secret, only
// whether one is saved.
"use strict";

const invoke = window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke;
const DASH = "—";
const POLL_MS = 2000;

const PAGES = {
  status: { title: "Status", build: buildStatus },
  board: { title: "Board", lead: "Where the companion finds your board.", build: buildBoard },
  lights: { title: "Lights", lead: "The lights in config.toml and whether the companion has found them.", build: buildLights },
  shortcuts: { title: "Shortcuts", lead: "The buttons on the board's shortcut page.", build: buildShortcuts },
  github: { title: "GitHub", lead: "What the board's GitHub tab follows.", build: buildGithub },
  transit: { title: "Transit", lead: "Where the Transit tab gets its departures.", build: buildTransit },
  websites: { title: "Websites", lead: "The sites the board checks are up.", build: buildWebsites },
  claude: { title: "Claude", lead: "Shows your Claude Code sessions on the board.", build: buildClaude },
  keys: { title: "Keys & tokens", lead: "Keys go to the Windows keychain and are never shown again.", build: buildKeys },
  updates: { title: "Updates", lead: "This app's version and updates.", build: buildUpdates },
};

const FEED_LABELS = {
  stats: "This PC",
  media: "Music",
  lights: "Lights",
  claude: "Claude",
  transit: "Transit",
  github: "GitHub",
  uptime: "Websites",
};

const state = {
  page: "status",
  status: null,
  settings: null,
  config: null,
  error: "",
  updateView: null,
  busy: new Set(),
};

// ---- small helpers ------------------------------------------------------------------------

/** An element with a class, optional attributes and children; strings become text nodes. */
function h(tag, cls, ...children) {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  for (const c of children) {
    if (c === null || c === undefined || c === false) continue;
    el.append(typeof c === "string" || typeof c === "number" ? document.createTextNode(String(c)) : c);
  }
  return el;
}

function text(value) {
  return value === null || value === undefined || value === "" ? DASH : String(value);
}

function duration(s) {
  if (s === null || s === undefined) return DASH;
  if (s < 60) return s + " s";
  const m = Math.floor(s / 60);
  if (m < 60) return m + " min";
  const hours = Math.floor(m / 60);
  return hours + " h " + (m % 60) + " min";
}

function ago(s) {
  if (s === null || s === undefined) return null;
  if (s < 5) return "just now";
  if (s < 60) return s + " s ago";
  const m = Math.floor(s / 60);
  if (m < 60) return m + " min ago";
  return Math.floor(m / 60) + " h ago";
}

function megabytes(bytes) {
  if (bytes === null || bytes === undefined) return DASH;
  const mb = bytes / (1024 * 1024);
  return (mb < 10 ? mb.toFixed(1) : Math.round(mb)) + " MB";
}

function errorText(e) {
  return typeof e === "string" ? e : (e && e.message) || "That didn't work.";
}

function call(command, args) {
  if (!invoke) return Promise.reject("The companion is not reachable from this page.");
  return invoke(command, args);
}

function pill(label, kind) {
  return h("span", "pill" + (kind ? " " + kind : ""), label);
}

function msgLine() {
  const el = h("p", "msg");
  el.setAttribute("role", "status");
  return el;
}

function say(el, message, kind) {
  el.textContent = message || "";
  el.className = "msg" + (kind ? " " + kind : "");
}

/** Runs a command from a button; the button is off while it runs and `line` hears the result. */
async function run(button, line, command, args, done) {
  button.disabled = true;
  say(line, "");
  try {
    const reply = await call(command, args);
    if (done) await done(reply);
  } catch (e) {
    say(line, errorText(e), "err");
  } finally {
    button.disabled = false;
  }
}

function button(label, onClick, primary) {
  const b = h("button", "btn" + (primary ? " pri" : ""), label);
  b.type = "button";
  b.addEventListener("click", () => onClick(b));
  return b;
}

/** A switch bound to an allow-listed setting. */
function toggle(key, label, line) {
  const b = h("button", "tog");
  b.type = "button";
  b.setAttribute("role", "switch");
  b.setAttribute("aria-label", label);
  b.setAttribute("aria-checked", String(Boolean(state.settings && state.settings[key])));
  b.addEventListener("click", async () => {
    const want = b.getAttribute("aria-checked") !== "true";
    b.disabled = true;
    say(line, "");
    try {
      await call("set_setting", { key, value: want });
      b.setAttribute("aria-checked", String(want));
      state.settings[key] = want;
      say(line, "Saved.", "good");
    } catch (e) {
      say(line, errorText(e), "err");
    } finally {
      b.disabled = false;
    }
  });
  return b;
}

function editConfigButton(line) {
  return button("Edit config.toml", (b) => run(b, line, "open_config_file"));
}

// ---- loading ------------------------------------------------------------------------------

async function loadStatus() {
  if (!invoke) {
    state.error = "The companion is not reachable from this page.";
    return;
  }
  try {
    state.status = await call("get_status");
    state.error = "";
  } catch (e) {
    state.error = errorText(e);
  }
}

async function loadSettings() {
  try {
    state.settings = await call("get_settings");
  } catch (e) {
    state.error = errorText(e);
  }
}

async function loadConfig() {
  try {
    state.config = await call("get_config");
  } catch (e) {
    state.error = errorText(e);
  }
}

// ---- the sidebar --------------------------------------------------------------------------

function connection() {
  const s = state.status;
  if (!s) return { label: DASH, kind: "", lead: "" };
  switch (s.state) {
    case "running":
      if (s.connected_for_s !== null) {
        return { label: "Connected", kind: "ok", lead: "Connected to your board. This page updates every couple of seconds." };
      }
      if (!s.paired) {
        return { label: "Not paired", kind: "run", lead: "This computer isn't paired with a board yet. Run bureau pair." };
      }
      return { label: "Connecting…", kind: "run", lead: "Looking for your board." };
    case "paused":
      return { label: "Paused", kind: "", lead: "Paused. Nothing is sent until you resume. The board keeps its own clock, weather and list." };
    case "blocked":
      return { label: "Blocked", kind: "run", lead: s.detail || "Another companion is running." };
    default:
      return { label: "Stopped", kind: "bad", lead: s.detail || "The companion stopped." };
  }
}

function updateSidebar() {
  const dot = document.querySelector('.nav[data-page="status"] i');
  dot.className = connection().kind;
  if (state.status) document.getElementById("foot").textContent = "Bureau " + state.status.version;
}

function show(page) {
  if (!Object.hasOwn(PAGES, page)) page = "status";
  state.page = page;
  for (const b of document.querySelectorAll(".nav")) {
    b.classList.toggle("on", b.dataset.page === page);
    if (b.dataset.page === page) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  }
  render(true);
}

async function render(fresh) {
  const page = state.page;
  const def = PAGES[page];
  document.getElementById("title").textContent = def.title;
  if (fresh) {
    // What a page needs is loaded when it opens, not at every status poll.
    const needs = [];
    if (page !== "status" && !state.settings) needs.push(loadSettings());
    else if (fresh && page !== "status") needs.push(loadSettings());
    if (["lights", "shortcuts", "github", "transit", "websites", "keys"].includes(page)) needs.push(loadConfig());
    if (needs.length) await Promise.all(needs);
    if (state.page !== page) return; // the person moved on meanwhile
  }
  document.getElementById("lead").textContent = page === "status" ? connection().lead : def.lead;
  const root = document.getElementById("page");
  root.replaceChildren(def.build());
}

// ---- Status -------------------------------------------------------------------------------

function feedRow(f) {
  const kind = f.error ? "bad" : f.last_ok_age_s === null ? "run" : "ok";
  const when = ago(f.last_ok_age_s);
  let right;
  if (f.error) right = "Trouble: " + f.error;
  else if (when === null) right = "Waiting for the first reading";
  else right = f.detail ? f.detail + " · " + when : "Updated " + when;
  const row = h("div", "row", h("span", "", h("span", "dot " + kind), FEED_LABELS[f.name] || f.name), h("span", "right", right));
  row.lastChild.title = right;
  return row;
}

function buildStatus() {
  const s = state.status;
  const wrap = h("div");
  if (!s) {
    wrap.append(h("p", "msg err", state.error || "Waiting for the companion…"));
    return wrap;
  }
  const c = connection();
  const facts = [
    "firmware " + text(s.board_firmware),
    "signal " + (s.board_signal_dbm === null ? DASH : "−" + Math.abs(s.board_signal_dbm) + " dBm"),
    "connected " + duration(s.connected_for_s),
  ].join(" · ");
  wrap.append(
    h("div", "card row", h("div", "", h("div", "big", text(s.board_host)), h("div", "k", facts)), pill(c.label, c.kind))
  );

  const cpu = s.usage.cpu_percent === null ? DASH : s.usage.cpu_percent.toFixed(1) + " %";
  const feeds = s.feeds.length;
  wrap.append(
    h(
      "div",
      "grid2",
      h("div", "card stat", h("div", "k", "This app is using"), h("div", "v", cpu + " CPU · " + megabytes(s.usage.memory_bytes)), h("div", "small", "the tray program; this window is extra while it is open")),
      h(
        "div",
        "card stat",
        h("div", "k", "Sending to the board"),
        h("div", "v", feeds === 0 ? DASH : feeds + (feeds === 1 ? " feed" : " feeds")),
        h("div", "small", feeds === 0 ? "nothing while not connected" : s.feeds.map((f) => FEED_LABELS[f.name] || f.name).join(", "))
      )
    )
  );

  const card = h("div", "card", h("div", "row", h("span", "card-title", "Feeds"), h("span", "small", "last update")));
  if (s.feeds.length === 0) card.append(h("div", "empty", "No feeds while the companion isn't connected."));
  for (const f of s.feeds) card.append(feedRow(f));
  wrap.append(card);

  const line = msgLine();
  const paused = s.state === "paused";
  const pauseBtn = button(s.state === "running" ? "Pause" : "Resume", (b) =>
    run(b, line, "set_paused", { paused: s.state === "running" }, async () => {
      // The companion changes state at once; show it without waiting for the next poll.
      await loadStatus();
      updateSidebar();
      if (state.page === "status") render(false);
    })
  );
  wrap.append(
    h(
      "div",
      "footer-row",
      h("span", "small", paused ? "Resume starts sending again." : "Pause stops sending until you resume."),
      h("span", "actions", pauseBtn, button("Open log folder", (b) => run(b, line, "open_log_folder")))
    ),
    line
  );
  if (state.error) wrap.append(h("p", "msg err", state.error));
  return wrap;
}

// ---- Board --------------------------------------------------------------------------------

function buildBoard() {
  const wrap = h("div");
  const line = msgLine();
  const st = state.settings || {};
  const host = h("input", "in");
  host.type = "text";
  host.value = st["board.host"] || "";
  host.setAttribute("aria-label", "Board host");
  host.autocomplete = "off";
  host.spellcheck = false;
  const port = h("input", "in short");
  port.type = "number";
  port.min = "1";
  port.max = "65535";
  port.value = st["board.tls_port"] || "";
  port.setAttribute("aria-label", "TLS port");
  const save = button(
    "Save",
    (b) =>
      run(b, line, "set_setting", { key: "board.host", value: host.value }, async () => {
        await call("set_setting", { key: "board.tls_port", value: Number(port.value) });
        await loadSettings();
        say(line, "Saved. The companion reconnects in a moment.", "good");
      }),
    true
  );
  const firmwareLine = msgLine();
  const paired = state.status && state.status.paired;
  wrap.append(
    h(
      "div",
      "card",
      h("div", "field", h("label", "", "Host"), host),
      h("div", "field", h("label", "", "TLS port"), port),
      h("div", "footer-row", h("span", "small", "A name such as bureau.local, or an IP address."), save),
      line
    ),
    h(
      "div",
      "card",
      h("div", "row", h("span", "", "Firmware updates", h("div", "small", "Offer new board firmware when one is released.")), toggle("updates.firmware", "Firmware updates", firmwareLine)),
      firmwareLine
    ),
    h(
      "div",
      "card",
      h("div", "row", h("span", "", "Paired with the board", h("div", "small", "The token itself is never shown.")), pill(paired ? "Paired" : "Not paired", paired ? "ok" : "run"))
    )
  );
  return wrap;
}

// ---- Lights -------------------------------------------------------------------------------

const LIGHT_STATES = {
  found: ["Found", "ok"],
  searching: ["Searching…", "run"],
  unreachable: ["Not found", "bad"],
  scene: ["Scene button", "ok"],
  unknown: [DASH, ""],
};

function buildLights() {
  const wrap = h("div");
  const line = msgLine();
  const configured = (state.config && state.config.lights) || [];
  const live = new Map(((state.status && state.status.lights) || []).map((l) => [l.id, l.state]));
  const card = h("div", "card");
  if (configured.length === 0) card.append(h("div", "empty", "No lights in config.toml yet."));
  for (const l of configured) {
    const found = live.get(l.id);
    const [label, kind] = found ? (Object.hasOwn(LIGHT_STATES, found) ? LIGHT_STATES[found] : LIGHT_STATES.unknown) : [DASH, ""];
    card.append(h("div", "list-row", h("span", "dot " + kind), h("div", "grow", h("div", "", text(l.name)), h("div", "small", text(l.kind))), h("span", "k", label)));
  }
  const rescan = button("Scan again", (b) =>
    run(b, line, "rescan_lights", undefined, async () => {
      say(line, "Looking again: the companion reconnects to rescan.", "good");
    })
  );
  wrap.append(
    card,
    h("div", "footer-row", h("span", "small", "Ordering and groups are coming. Hide and show on the board come later."), h("span", "actions", rescan, editConfigButton(line))),
    line
  );
  return wrap;
}

// ---- read-only sections -------------------------------------------------------------------

function readOnly(rows, emptyText, line) {
  const card = h("div", "card");
  if (rows.length === 0) card.append(h("div", "empty", emptyText));
  for (const r of rows) card.append(r);
  return [card, h("div", "footer-row", h("span", "small", "Edit these in config.toml; the companion picks changes up when it restarts."), h("span", "actions", editConfigButton(line))), line];
}

function listRow(name, detail) {
  return h("div", "list-row", h("div", "grow", h("div", "", text(name)), detail ? h("div", "small", detail) : null));
}

function buildShortcuts() {
  const line = msgLine();
  const rows = ((state.config && state.config.shortcuts) || []).map((s) => listRow(s.label, s.kind + " · id " + s.id));
  return h("div", "", ...readOnly(rows, "No shortcuts in config.toml yet.", line));
}

function buildTransit() {
  const line = msgLine();
  const t = (state.config && state.config.transit) || { source: "none", stops: [], hours: [] };
  const rows = [];
  if (t.source !== "none") {
    rows.push(listRow("Source", t.source));
    rows.push(listRow("Stops", t.stops.length ? t.stops.join(", ") : DASH));
    rows.push(listRow("Asks during", t.hours.length ? t.hours.join(", ") : "no limit written"));
  }
  return h("div", "", ...readOnly(rows, "Transit isn't set up in config.toml.", line));
}

function buildWebsites() {
  const line = msgLine();
  const rows = ((state.config && state.config.websites) || []).map((s) => listRow(s.name, s.host));
  return h("div", "", ...readOnly(rows, "No websites in config.toml yet.", line));
}

// ---- GitHub -------------------------------------------------------------------------------

function buildGithub() {
  const wrap = h("div");
  const line = msgLine();
  const repos = (state.settings && state.settings["github.repos"]) || [];
  const input = h("input", "in");
  input.type = "text";
  input.value = repos.join(", ");
  input.placeholder = "owner/name, owner/name";
  input.autocomplete = "off";
  input.spellcheck = false;
  input.setAttribute("aria-label", "Repositories");
  const token = ((state.config && state.config.secrets) || []).find((s) => s.name === "github");
  const save = button(
    "Save",
    (b) => {
      const list = input.value.split(",").map((r) => r.trim()).filter((r) => r.length > 0);
      return run(b, line, "set_setting", { key: "github.repos", value: list }, async () => {
        await loadSettings();
        await loadConfig();
        say(line, "Saved. The companion reconnects in a moment.", "good");
      });
    },
    true
  );
  wrap.append(
    h(
      "div",
      "card",
      h("div", "field", h("label", "", "Repositories"), input),
      h("div", "footer-row", h("span", "small", "Up to 6, written owner/name and separated by commas."), save),
      line
    ),
    h("div", "card", h("div", "row", h("span", "", "GitHub token", h("div", "small", "Set it under Keys & tokens.")), pill(token && token.saved ? "Saved" : "Not set", token && token.saved ? "ok" : "run"))),
    h("div", "footer-row", h("span", "small", "The rest of the GitHub options are in config.toml."), h("span", "actions", editConfigButton(line)))
  );
  return wrap;
}

// ---- Claude -------------------------------------------------------------------------------

function buildClaude() {
  const line = msgLine();
  return h(
    "div",
    "",
    h("div", "card", h("div", "row", h("span", "", "Show Claude Code sessions", h("div", "small", "Needs the hooks from bureau claude-hook; see the README.")), toggle("claude.enabled", "Claude Code on the board", line)), line),
    h("div", "footer-row", h("span", "small", "Which lights flash and the usage alert are in config.toml."), h("span", "actions", editConfigButton(line)))
  );
}

// ---- Keys & tokens ------------------------------------------------------------------------

function keyRow(secret) {
  const line = msgLine();
  const input = h("input", "in");
  input.type = "password";
  input.autocomplete = "off";
  input.spellcheck = false;
  input.placeholder = secret.saved ? "Replace the saved value" : "Paste it here";
  input.setAttribute("aria-label", secret.label);
  const save = button(
    "Save",
    (b) => {
      if (input.value.length === 0) {
        say(line, "Paste a value first.", "err");
        return Promise.resolve();
      }
      return run(b, line, "set_secret", { name: secret.name, value: input.value }, async () => {
        input.value = "";
        await loadConfig();
        render(false);
      });
    },
    true
  );
  return h("div", "card", h("div", "row", h("span", "card-title", secret.label), pill(secret.saved ? "Saved" : "Not set", secret.saved ? "ok" : "")), h("div", "field", input, save), line);
}

function buildKeys() {
  const wrap = h("div");
  const secrets = (state.config && state.config.secrets) || [];
  if (secrets.length === 0) wrap.append(h("p", "msg", "Loading…"));
  for (const s of secrets) wrap.append(keyRow(s));
  wrap.append(h("p", "small", "The board's own token is set by pairing and can't be changed here."));
  return wrap;
}

// ---- Updates ------------------------------------------------------------------------------

function buildUpdates() {
  const s = state.status;
  const update = state.updateView || (s && s.update);
  const line = msgLine();
  const result = h("div", "small", update ? update.message : DASH);
  const check = button("Check now", (b) =>
    run(b, line, "check_update_now", undefined, (view) => {
      state.updateView = view;
      result.textContent = view.message;
    })
  );
  const autoLine = msgLine();
  return h(
    "div",
    "",
    h("div", "card", h("div", "row", h("span", "", "Version", h("div", "small", "Bureau companion")), h("span", "big", s ? s.version : DASH))),
    h("div", "card", h("div", "row", h("span", "", "Updates", result), check), line),
    h("div", "card", h("div", "row", h("span", "", "Start with Windows", h("div", "small", "Starts this app in the tray when you sign in.")), toggle("app.autostart", "Start with Windows", autoLine)), autoLine)
  );
}

// ---- start --------------------------------------------------------------------------------

let timer = null;

async function tick() {
  await loadStatus();
  updateSidebar();
  if (state.page === "status") render(false);
  else if (state.page === "lights" || state.page === "board") {
    // These pages show a little live data (lights found, paired); they are rebuilt only when
    // nothing in them is being typed into.
    const active = document.activeElement;
    if (!(active && active.tagName === "INPUT")) render(false);
  }
}

function startPolling() {
  if (timer !== null) return;
  timer = setInterval(tick, POLL_MS);
}

function stopPolling() {
  if (timer === null) return;
  clearInterval(timer);
  timer = null;
}

for (const b of document.querySelectorAll(".nav")) {
  b.addEventListener("click", () => show(b.dataset.page));
}

// Polling runs only while the window is shown; a minimised or hidden window stops it.
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    stopPolling();
  } else {
    tick();
    startPolling();
  }
});

(async function start() {
  const wanted = window.location.hash.replace("#", "");
  await Promise.all([loadStatus(), loadSettings()]);
  updateSidebar();
  show(Object.hasOwn(PAGES, wanted) ? wanted : "status");
  startPolling();
})();

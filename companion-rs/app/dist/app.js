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
  lights: { title: "Lights", lead: "Which lights the board shows, in what order, and which are grouped.", build: buildLights },
  shortcuts: { title: "Shortcuts", lead: "The buttons on the board's shortcut page.", build: buildShortcuts },
  github: { title: "GitHub", lead: "What the board's GitHub tab follows.", build: buildGithub },
  transit: { title: "Transit", lead: "Where the Transit tab gets its departures.", build: buildTransit },
  websites: { title: "Websites", lead: "The sites the board checks are up.", build: buildWebsites },
  claude: { title: "Claude", lead: "Shows your Claude Code sessions on the board.", build: buildClaude },
  keys: { title: "Keys & tokens", lead: "Keys go to the Windows keychain and are never shown again.", build: buildKeys },
  updates: { title: "Updates", lead: "This app's version and updates.", build: buildUpdates },
};

// How bad each standing is, as the dot's colour; the words and what to do come with it.
const DOT = { good: "ok", working: "run", attention: "run", bad: "bad", idle: "" };

const state = {
  page: "status",
  status: null,
  settings: null,
  config: null,
  // What couldn't be loaded, and why; each entry is cleared by its own next success.
  errors: { status: "", settings: "", config: "" },
  updateView: null,
  liveBox: null,
  pairedBox: null,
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

/** After a save: shows what was saved, as the companion tidied it. Not over something typed
 * meanwhile, nor when the settings couldn't be read back. */
function refreshField(input, sent, saved) {
  if (state.errors.settings === "" && input.value === sent) input.value = saved;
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
      if (state.settings) state.settings[key] = want; // null when the settings couldn't be loaded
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

/** Loads `state[name]` with `command`; a failure keeps what was there and is shown on every page. */
async function load(name, command) {
  try {
    state[name] = await call(command);
    state.errors[name] = "";
  } catch (e) {
    state.errors[name] = errorText(e);
  }
  drawErrors();
}

const loadStatus = () => load("status", "get_status");
const loadSettings = () => load("settings", "get_settings");
const loadConfig = () => load("config", "get_config");

/** Above every page's content; a page being drawn again doesn't touch it. */
const errorLine = msgLine();

function drawErrors() {
  // A broken config.toml fails two of them with the same words: say them once.
  const all = [...new Set(Object.values(state.errors).filter((e) => e !== ""))].join(" ");
  if (errorLine.textContent !== all) say(errorLine, all, "err");
}

// ---- the sidebar --------------------------------------------------------------------------

/** The companion's standing as the companion says it: label, sentence, what to do. */
function connection() {
  const s = state.status;
  if (!s) return { label: DASH, kind: "", lead: "" };
  const st = s.standing;
  return { label: st.label, kind: DOT[st.severity] ?? "", lead: st.todo ? st.sentence + " " + st.todo : st.sentence };
}

/** A command of the command line program, spelled as this computer has it. */
function cli(rest) {
  return (state.status ? state.status.command : "the command line program") + " " + rest;
}

function updateSidebar() {
  const dot = document.querySelector('.nav[data-page="status"] i');
  dot.className = connection().kind;
  if (state.status) document.getElementById("foot").textContent = "Bureau " + state.status.version;
}

function show(page) {
  if (!Object.hasOwn(PAGES, page)) page = "status";
  state.page = page;
  layoutUi = null; // a page opened again starts from the file
  say(statusLine, "");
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
    if (page !== "status") needs.push(loadSettings());
    if (["lights", "shortcuts", "github", "transit", "websites", "keys"].includes(page)) needs.push(loadConfig());
    if (needs.length) await Promise.all(needs);
    if (state.page !== page) return; // the person moved on meanwhile
  }
  document.getElementById("lead").textContent = page === "status" ? connection().lead : def.lead;
  const root = document.getElementById("page");
  drawErrors();
  root.replaceChildren(errorLine, def.build());
}

// ---- Status -------------------------------------------------------------------------------

/** What the Status page's buttons answered. One element for good: the page is drawn again every
 * two seconds, and a message made with it would be gone before it is read. */
const statusLine = msgLine();

function feedRow(f) {
  const kind = f.error ? "bad" : f.last_ok_age_s === null ? "run" : "ok";
  const when = ago(f.last_ok_age_s);
  let right;
  if (f.error) right = "Trouble: " + f.error;
  else if (when === null) right = "Waiting for the first reading";
  else right = f.detail ? f.detail + " · " + when : "Updated " + when;
  const row = h("div", "row", h("span", "", h("span", "dot " + kind), f.label), h("span", "right", right));
  row.lastChild.title = right;
  return row;
}

function buildStatus() {
  const s = state.status;
  const wrap = h("div");
  if (!s) {
    if (!state.errors.status) wrap.append(h("p", "msg", "Waiting for the companion…"));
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
        h("div", "small", feeds === 0 ? "nothing while not connected" : s.feeds.map((f) => f.label).join(", "))
      )
    )
  );

  const card = h("div", "card", h("div", "row", h("span", "card-title", "Feeds"), h("span", "small", "last update")));
  if (s.feeds.length === 0) card.append(h("div", "empty", "No feeds while the companion isn't connected."));
  for (const f of s.feeds) card.append(feedRow(f));
  wrap.append(card);

  const line = statusLine;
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
  return wrap;
}

// ---- Board --------------------------------------------------------------------------------

/** The one live thing on the Board page. Only it is drawn when a status poll arrives: drawing the
 * page again would throw away what is typed in the form. */
function drawPaired() {
  if (!state.pairedBox) return; // a poll came while the page was still loading: it draws it itself
  const paired = state.status && state.status.paired;
  state.pairedBox.replaceChildren(pill(paired ? "Paired" : "Not paired", paired ? "ok" : "run"));
}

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
    (b) => {
      const sent = [host.value, port.value];
      // One change: a refused port must not leave the new host saved.
      return run(b, line, "set_setting", { key: "board", value: { host: sent[0], tls_port: Number(sent[1]) } }, async () => {
        await loadSettings();
        const now = state.settings || {};
        refreshField(host, sent[0], now["board.host"] || "");
        refreshField(port, sent[1], now["board.tls_port"] || "");
        say(line, "Saved. The companion reconnects in a moment.", "good");
      });
    },
    true
  );
  state.pairedBox = h("span");
  drawPaired();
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
      h("div", "row", h("span", "", "Paired with the board", h("div", "small", "The token itself is never shown.")), state.pairedBox)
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

/** The found / not found list, drawn into `state.liveBox` (also when a status poll arrives). */
function drawLiveLights() {
  const configured = (state.config && state.config.lights) || [];
  const live = new Map(((state.status && state.status.lights) || []).map((l) => [l.id, l.state]));
  const card = h("div", "card");
  if (configured.length === 0) card.append(h("div", "empty", "No lights in config.toml yet."));
  for (const l of configured) {
    const found = live.get(l.id);
    const [label, kind] = found ? (Object.hasOwn(LIGHT_STATES, found) ? LIGHT_STATES[found] : LIGHT_STATES.unknown) : [DASH, ""];
    card.append(h("div", "list-row", h("span", "dot " + kind), h("div", "grow", h("div", "", text(l.name)), h("div", "small", text(l.kind))), h("span", "k", label)));
  }
  state.liveBox.replaceChildren(card);
}

function buildLights() {
  const wrap = h("div");
  const line = msgLine();
  state.liveBox = h("div");
  drawLiveLights();
  const rescan = button("Scan again", (b) =>
    run(b, line, "rescan_lights", undefined, async () => {
      say(line, "Looking again: the companion reconnects to rescan.", "good");
    })
  );
  wrap.append(
    layoutEditor(),
    h("div", "card-title section", "Found on the network"),
    state.liveBox,
    h("div", "footer-row", h("span", "small", "Light addresses and kinds are in config.toml."), h("span", "actions", rescan, editConfigButton(line))),
    line
  );
  return wrap;
}

// ---- Lights: the layout editor ------------------------------------------------------------

// The rules (which entries reach the board, what an id or a name may be, when a save is refused)
// are the companion's: the page keeps the draft and draws what `review_light_layout` makes of it.

/** The draft the person is editing; null until the page builds it from the config view. */
let layoutUi = null;

function newLayoutUi() {
  const v = (state.config && state.config.layout) || { entries: [], groups: [], lights: [], warning: null };
  return {
    lights: v.lights.map((l) => ({ id: l.id, name: l.name })),
    groups: v.groups.map((g) => ({ id: g.id, name: g.name, members: g.members.slice() })),
    order: v.entries.map((e) => e.id),
    hidden: new Set(v.entries.filter((e) => e.hidden).map((e) => e.id)),
    warning: v.warning,
    base: v.fingerprint || null, // what the file said when this draft began (the save sends it back)
    // set: the view could not show everything, so a save would rewrite the file
    cut: v.cut || (state.config ? null : "The lights couldn't be loaded, so the layout can't be saved."),
    verdict: null, // the companion's last review of the draft
    asked: 0, // reviews asked for: only the latest one is drawn
    dirty: false,
    list: h("div"),
    line: msgLine(),
    el: null,
  };
}

function groupOf(ui, lightId) {
  return ui.groups.find((g) => g.members.includes(lightId)) || null;
}

function lightName(ui, id) {
  const l = ui.lights.find((x) => x.id === id);
  return l ? l.name : id;
}

/** The draft as the companion takes it; `latest`: with each group's name as last typed, also
 * while its review is still on the way (the save's own review refuses one the rules don't take). */
function layoutEdit(ui, latest) {
  const nameOf = (g) => (latest && g.typed != null ? g.typed : g.name);
  return {
    groups: ui.groups.map((g) => ({ id: g.id, name: nameOf(g), members: g.members.slice() })),
    order: ui.order.slice(),
    hidden: ui.order.filter((id) => ui.hidden.has(id)),
  };
}

/** The companion's review of `edit` (the draft unless given), and of the new-group form if asked. */
function reviewLayout(ui, newGroup, edit) {
  return call("review_light_layout", { layout: edit || layoutEdit(ui), newGroup: newGroup || null, base: ui.base });
}

/** What the review says of one field (`name:<id>`, `members:<id>`), or "". */
function problemOf(v, field) {
  const p = v.problems.find((x) => x.field === field);
  return p ? p.text : "";
}

function markDirty(ui) {
  ui.dirty = true;
  say(ui.line, "");
}

/** Focuses the first of `keys` that is there and not disabled (a moved row may have lost a button). */
function focusFirst(ui, keys) {
  for (const key of [].concat(keys)) {
    const el = [...ui.list.querySelectorAll("[data-key]")].find((x) => x.dataset.key === key);
    if (el && !el.disabled) {
      el.focus();
      return;
    }
  }
}

/** The labels of a row that carry an entry's name, after a rename (no rebuild: focus stays). */
function nameEntry(ui, id, name) {
  const row = [...ui.list.querySelectorAll(".lay-row")].find((r) => r.dataset.id === id);
  if (!row) return;
  row.querySelector(".ename").textContent = text(name);
  for (const [key, label] of [["up:", "Move " + name + " up"], ["down:", "Move " + name + " down"], ["show:", "Show " + name + " on the board"]]) {
    const el = [...row.querySelectorAll("[data-key]")].find((x) => x.dataset.key === key + id);
    if (el) el.setAttribute("aria-label", label);
  }
}

/** Redraws the lists from a review of the draft; `focusKey` (or a list of them, best first) names
 * the control to focus. */
async function drawLayout(ui, focusKey) {
  const asked = ++ui.asked;
  let v;
  try {
    v = await reviewLayout(ui);
  } catch (e) {
    if (asked !== ui.asked || layoutUi !== ui) return;
    say(ui.line, errorText(e), "err");
    // what was drawn stays; with nothing drawn yet, a way to ask again
    if (!ui.verdict) {
      ui.list.replaceChildren(
        h("div", "card", h("div", "empty", "The layout couldn't be read."), button("Try again", () => drawLayout(ui, focusKey)))
      );
    }
    return;
  }
  if (asked !== ui.asked || layoutUi !== ui) return;
  ui.verdict = v;
  ui.order = v.entries.map((e) => e.id);
  ui.hidden = new Set(v.entries.filter((e) => e.hidden).map((e) => e.id));
  if (v.stale) say(ui.line, v.stale, "err");
  const maxShown = v.max_shown;
  const shown = v.entries.filter((e) => e.on_board).length;
  const unhidden = v.entries.filter((e) => !e.hidden).length;
  const count = h("span", "pill" + (unhidden > maxShown ? " run" : " ok"), shown + " of " + maxShown + " shown");
  const card = h("div", "card");
  card.append(
    h("div", "row", h("span", "card-title", "Board order"), count),
    h("div", "small", "The board shows the first " + maxShown + " entries that are not hidden. Drag a row or use the arrows to reorder.")
  );
  if (unhidden > maxShown) {
    card.append(h("div", "small warn", "More than " + maxShown + " are switched on: only the first " + maxShown + " appear on the board, the rest wait. Hide one to bring the next in."));
  }
  if (v.entries.length === 0) card.append(h("div", "empty", "No lights in config.toml yet."));
  const rows = h("div", "lay-list");
  v.entries.forEach((e, i) => rows.append(entryRow(ui, e, i)));
  card.append(rows);
  if (ui.warning) card.append(h("div", "small warn", ui.warning));

  const groups = h("div", "card", h("div", "row", h("span", "card-title", "Groups"), h("span", "small", "Lights in a group share one card.")));
  if (ui.groups.length === 0) groups.append(h("div", "empty", "No groups yet."));
  for (const g of ui.groups) groups.append(groupBox(ui, g, v));
  groups.append(newGroupForm(ui, v));

  ui.list.replaceChildren(card, groups);
  if (focusKey) focusFirst(ui, focusKey);
}

function moveEntry(ui, id, to) {
  const from = ui.order.indexOf(id);
  if (from < 0 || to < 0 || to >= ui.order.length || from === to) return;
  ui.order.splice(from, 1);
  ui.order.splice(to, 0, id);
  markDirty(ui);
}

let dragId = null;

/** `e` is an entry of the review: id, name, members (a group's), hidden, on_board. */
function entryRow(ui, e, i) {
  const id = e.id;
  const row = h("div", "list-row lay-row");
  row.dataset.id = id;
  const handle = h("span", "handle", "⋮⋮");
  handle.setAttribute("aria-hidden", "true");
  handle.draggable = true; // only the handle starts a drag; the arrows are the keyboard path
  const detail = e.members ? "Group of " + e.members.length + ": " + (e.members.map((m) => lightName(ui, m)).join(", ") || DASH) : "Light";
  const hiddenNote = e.hidden ? pill("Hidden", "") : e.on_board ? null : pill("Not on the board", "run");
  const up = button("↑", () => {
    moveEntry(ui, id, i - 1);
    drawLayout(ui, ["up:" + id, "down:" + id, "show:" + id]);
  });
  up.classList.add("sm");
  up.disabled = i === 0;
  up.setAttribute("aria-label", "Move " + e.name + " up");
  up.dataset.key = "up:" + id;
  const down = button("↓", () => {
    moveEntry(ui, id, i + 1);
    drawLayout(ui, ["down:" + id, "up:" + id, "show:" + id]);
  });
  down.classList.add("sm");
  down.disabled = i === ui.order.length - 1;
  down.setAttribute("aria-label", "Move " + e.name + " down");
  down.dataset.key = "down:" + id;
  const sw = h("button", "tog");
  sw.type = "button";
  sw.setAttribute("role", "switch");
  sw.setAttribute("aria-label", "Show " + e.name + " on the board");
  sw.setAttribute("aria-checked", String(!e.hidden));
  sw.dataset.key = "show:" + id;
  sw.addEventListener("click", () => {
    if (ui.hidden.has(id)) ui.hidden.delete(id);
    else ui.hidden.add(id);
    markDirty(ui);
    drawLayout(ui, "show:" + id);
  });
  row.append(handle, h("div", "grow", h("div", "ename", text(e.name)), h("div", "small", detail)), ...(hiddenNote ? [hiddenNote] : []), h("span", "lay-ctl", up, down, sw));

  handle.addEventListener("dragstart", (ev) => {
    dragId = id;
    ev.dataTransfer.effectAllowed = "move";
    ev.dataTransfer.setData("text/plain", id);
    ev.dataTransfer.setDragImage(row, 0, 0);
    row.classList.add("dragging");
  });
  handle.addEventListener("dragend", () => {
    dragId = null;
    for (const r of ui.list.querySelectorAll(".lay-row")) r.classList.remove("dragging", "over-before", "over-after");
  });
  row.addEventListener("dragover", (ev) => {
    if (dragId === null || dragId === id) return;
    ev.preventDefault();
    ev.dataTransfer.dropEffect = "move";
    const rect = row.getBoundingClientRect();
    const after = ev.clientY > rect.top + rect.height / 2;
    row.classList.toggle("over-before", !after);
    row.classList.toggle("over-after", after);
  });
  row.addEventListener("dragleave", () => row.classList.remove("over-before", "over-after"));
  row.addEventListener("drop", (ev) => {
    if (dragId === null || dragId === id) return;
    ev.preventDefault();
    const dragged = dragId;
    dragId = null;
    const rect = row.getBoundingClientRect();
    const after = ev.clientY > rect.top + rect.height / 2;
    // the target's place once the dragged row is out of the list
    const without = ui.order.filter((x) => x !== dragged);
    moveEntry(ui, dragged, without.indexOf(id) + (after ? 1 : 0));
    drawLayout(ui, ["up:" + dragged, "down:" + dragged, "show:" + dragged]);
  });
  return row;
}

function groupBox(ui, g, v) {
  const name = h("input", "in");
  name.type = "text";
  name.value = g.name;
  name.autocomplete = "off";
  name.spellcheck = false;
  name.setAttribute("aria-label", "Name of group " + g.name);
  name.dataset.key = "gname:" + g.id;
  const problem = h("p", "msg err");
  problem.setAttribute("role", "status");
  let asked = 0;
  let bad = false;
  name.addEventListener("input", async () => {
    const n = ++asked;
    const typed = name.value;
    g.typed = typed; // a Save before the review is back saves this, not the name before it
    const edit = layoutEdit(ui);
    const mine = edit.groups.find((x) => x.id === g.id);
    if (mine) mine.name = typed;
    let why;
    try {
      const r = await reviewLayout(ui, null, edit);
      if (n !== asked || layoutUi !== ui) return;
      why = problemOf(r, "name:" + g.id);
      if (why === "" && r.stale) say(ui.line, r.stale, "err");
    } catch (e) {
      why = errorText(e);
    }
    bad = why !== "";
    say(problem, why, "err");
    if (!bad) {
      g.name = typed;
      nameEntry(ui, g.id, g.name);
      markDirty(ui);
    }
  });
  name.addEventListener("change", () => {
    // no rebuild here: it would swallow the click that caused the blur
    if (bad) {
      name.value = g.name;
      g.typed = null;
    }
    bad = false;
    say(problem, "");
  });
  const del = button("Delete group", () => {
    // its lights take the group's place in the order
    const at = ui.order.indexOf(g.id);
    ui.groups = ui.groups.filter((x) => x !== g);
    ui.hidden.delete(g.id);
    if (at >= 0) ui.order.splice(at, 1, ...g.members);
    markDirty(ui);
    drawLayout(ui, "newname");
  });
  const picks = h("div", "check-list");
  const full = g.members.length >= v.max_members;
  for (const l of ui.lights) {
    const other = groupOf(ui, l.id);
    if (other && other !== g) continue;
    const box = h("input");
    box.type = "checkbox";
    box.checked = g.members.includes(l.id);
    box.disabled = !box.checked && full;
    box.dataset.key = "m:" + g.id + ":" + l.id;
    box.addEventListener("change", () => {
      if (box.checked) g.members.push(l.id);
      else g.members = g.members.filter((m) => m !== l.id);
      markDirty(ui);
      drawLayout(ui, box.dataset.key);
    });
    const label = h("label", "check", box, h("span", "", text(l.name)));
    picks.append(label);
  }
  if (picks.children.length === 0) picks.append(h("div", "small", "Every light is in another group."));
  const note = problemOf(v, "members:" + g.id) || g.members.length + " of " + v.max_members + " lights";
  return h(
    "div",
    "group-box",
    h("div", "field", h("label", "", "Name"), name, del),
    h("div", "small", "id " + g.id + " · " + note),
    problem,
    picks
  );
}

function newGroupForm(ui, v) {
  const name = h("input", "in");
  name.type = "text";
  name.autocomplete = "off";
  name.spellcheck = false;
  name.placeholder = "Living room";
  name.setAttribute("aria-label", "New group name");
  name.dataset.key = "newname";
  const id = h("input", "in short");
  id.type = "text";
  id.autocomplete = "off";
  id.spellcheck = false;
  id.setAttribute("aria-label", "New group id");
  let idTouched = false;
  const line = msgLine();
  let asked = 0;
  name.addEventListener("input", async () => {
    say(line, "");
    if (idTouched) return;
    const n = ++asked;
    try {
      const r = await reviewLayout(ui, { name: name.value, id: null });
      if (n === asked && !idTouched && r.new_group) id.value = r.new_group.id;
    } catch (e) {
      say(line, errorText(e), "err");
    }
  });
  id.addEventListener("input", () => {
    idTouched = true;
    say(line, "");
  });
  const add = button("New group", async () => {
    const ask = { name: name.value, id: id.value };
    let why;
    try {
      const r = await reviewLayout(ui, ask);
      why = r.new_group ? r.new_group.problem : null;
    } catch (e) {
      why = errorText(e);
    }
    if (layoutUi !== ui) return;
    if (why) {
      say(line, why, "err");
      return;
    }
    ui.groups.push({ id: ask.id, name: ask.name, members: [] });
    ui.order.push(ask.id);
    markDirty(ui);
    drawLayout(ui, "gname:" + ask.id);
  });
  return h(
    "div",
    "group-box",
    h("div", "field", h("label", "", "New group"), name),
    h("div", "field", h("label", "", "Id"), id, add),
    h("div", "small", "The id is made from the name; change it if you like (up to " + v.max_id_bytes + " bytes). It can't be changed later."),
    line
  );
}

let layoutChecking = false;

/** When the window is used again: an untouched draft follows config.toml; an edited one is told. */
async function checkLayoutChanged() {
  const ui = layoutUi;
  if (!ui || state.page !== "lights" || layoutChecking || !invoke) return;
  layoutChecking = true;
  try {
    const fresh = await call("get_config");
    if (layoutUi !== ui || state.page !== "lights") return;
    if (!fresh.layout || fresh.layout.fingerprint === ui.base) return;
    if (!ui.dirty) {
      state.config = fresh;
      layoutUi = null;
      render(false);
    } else {
      // told, not redrawn: a redraw would take the focus from what is being edited
      const v = await reviewLayout(ui);
      if (layoutUi === ui && v.stale) say(ui.line, v.stale, "err");
    }
  } catch (e) {
    // the next focus tries again
  } finally {
    layoutChecking = false;
  }
}

window.addEventListener("focus", checkLayoutChanged);

function layoutEditor() {
  if (layoutUi === null) {
    layoutUi = newLayoutUi();
    drawLayout(layoutUi);
    const ui = layoutUi;
    const save = button(
      "Save layout",
      (b) => {
        if (ui.cut) {
          say(ui.line, ui.cut, "err");
          return Promise.resolve();
        }
        const layout = layoutEdit(ui, true);
        // the companion's rules first, so the refusal is in the page's words
        return run(b, ui.line, "review_light_layout", { layout, newGroup: null, base: ui.base }, async (v) => {
          if (v.refused) {
            say(ui.line, v.refused, "err");
            return;
          }
          await run(b, ui.line, "set_light_layout", { layout, base: ui.base }, async () => {
            await loadConfig();
            layoutUi = null;
            // the person may have gone to another page while this ran
            if (state.page !== "lights") return;
            render(false);
            say(layoutUi.line, "Saved. The companion reconnects in a moment.", "good");
          });
        });
      },
      true
    );
    const discard = button("Discard changes", () => {
      layoutUi = null;
      render(false);
    });
    if (ui.cut) say(ui.line, ui.cut, "err");
    ui.el = h("div", "", ui.list, h("div", "footer-row", h("span", "small", "Changes apply when you save."), h("span", "actions", discard, save)), ui.line);
  }
  return layoutUi.el;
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
  const rows = ((state.config && state.config.shortcuts) || []).map((s) => listRow(s.label, s.problem || s.kind + " · id " + s.id));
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
      const sent = input.value;
      const list = sent.split(",").map((r) => r.trim()).filter((r) => r.length > 0);
      return run(b, line, "set_setting", { key: "github.repos", value: list }, async () => {
        await loadSettings();
        await loadConfig();
        refreshField(input, sent, ((state.settings && state.settings["github.repos"]) || []).join(", "));
        say(line, "Saved. The companion reconnects in a moment.", "good");
      });
    },
    true
  );
  // The field would be empty for want of the list, not because there is none: a save would clear it.
  save.disabled = !state.settings;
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
    h("div", "card", h("div", "row", h("span", "", "Show Claude Code sessions", h("div", "small", "Needs Bureau's hooks in Claude Code: run " + cli("claude-setup --write") + " once.")), toggle("claude.enabled", "Claude Code on the board", line)), line),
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
  input.setAttribute("aria-label", secret.label);
  const saved = h("span");
  const draw = (s) => {
    input.placeholder = s.saved ? "Replace the saved value" : "Paste it here";
    saved.replaceChildren(pill(s.saved ? "Saved" : "Not set", s.saved ? "ok" : ""));
  };
  draw(secret);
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
        // Only this row: the others may hold a key that is typed and not saved yet.
        draw(((state.config && state.config.secrets) || []).find((s) => s.name === secret.name) || secret);
        say(line, "Saved.", "good");
      });
    },
    true
  );
  return h("div", "card", h("div", "row", h("span", "card-title", secret.label), saved), h("div", "field", input, save), line);
}

function buildKeys() {
  const wrap = h("div");
  const secrets = (state.config && state.config.secrets) || [];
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
    h(
      "div",
      "card",
      h("div", "row", h("span", "", "Updates", result), check),
      h("div", "small", "To install one, run " + cli("self-update") + " in a terminal. It checks the publisher's signature and asks first. (bureau-cli.exe is in %LOCALAPPDATA%\\Programs\\Bureau.)"),
      line
    ),
    h("div", "card", h("div", "row", h("span", "", "Start with Windows", h("div", "small", "Starts this app in the tray when you sign in.")), toggle("app.autostart", "Start with Windows", autoLine)), autoLine)
  );
}

// ---- start --------------------------------------------------------------------------------

let timer = null;

async function tick() {
  await loadStatus();
  updateSidebar();
  if (state.page === "status") render(false);
  else if (state.page === "lights") {
    // Only the found list is live; the layout being edited is never rebuilt under the person.
    drawLiveLights();
  } else if (state.page === "board") {
    drawPaired();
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

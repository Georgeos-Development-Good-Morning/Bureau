// Shows what get_status returns. Everything is written with textContent: nothing from the
// companion is ever parsed as HTML.
const invoke = window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke;
const list = document.getElementById("status");
const error = document.getElementById("error");

function row(name, value) {
  const dt = document.createElement("dt");
  dt.textContent = name;
  const dd = document.createElement("dd");
  dd.textContent = value === null || value === undefined || value === "" ? "—" : String(value);
  list.append(dt, dd);
}

async function refresh() {
  error.textContent = "";
  if (!invoke) {
    error.textContent = "The companion is not reachable from this page.";
    return;
  }
  try {
    const s = await invoke("get_status");
    list.replaceChildren();
    row("Version", s.version);
    row("State", s.state);
    row("Detail", s.detail);
    row("Paired", s.paired ? "yes" : "no");
    row("Board", s.board_host);
    row("Board firmware", s.board_firmware);
    row("Last report (s ago)", s.board_report_age_s);
    row("Update", s.update.message);
  } catch (e) {
    error.textContent = String(e);
  }
}

document.getElementById("refresh").addEventListener("click", refresh);
refresh();

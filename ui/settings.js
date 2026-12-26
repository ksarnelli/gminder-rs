import { $, applyColors, el, invoke, start } from "./common.js";

const pages = [...document.querySelectorAll("section")];
const fields = [...document.querySelectorAll("[data-key]")];
let settings;

function showPage(name) {
  for (const page of pages) page.hidden = page.id !== name;
  for (const button of document.querySelectorAll("nav button")) {
    if (button.dataset.page === name) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  showError("");
}

function showError(text) {
  $("#banner").textContent = text;
  $("#banner").hidden = !text;
}

async function attempt(command, args) {
  try {
    const result = await invoke(command, args);
    showError("");
    return result;
  } catch (error) {
    showError(String(error));
  }
}

for (const button of document.querySelectorAll("nav button")) {
  button.addEventListener("click", () => showPage(button.dataset.page));
}

// Preferences: every change is saved at once --------------------------------------------------------

function read(key) {
  return key.split(".").reduce((value, part) => value[part], settings);
}

function write(key, value) {
  const parts = key.split(".");
  const last = parts.pop();
  parts.reduce((target, part) => target[part], settings)[last] = value;
}

function fillFields() {
  for (const field of fields) {
    if (field === document.activeElement && field.type === "number") continue;
    if (field.type === "checkbox") field.checked = read(field.dataset.key);
    else field.value = read(field.dataset.key);
    // A voice that has since been uninstalled.
    if (field.id === "voice" && field.selectedIndex < 0) field.value = "";
  }
  drawSound();
}

async function save() {
  const { autostart, version, build, ...rest } = settings;
  const saved = await attempt("save_settings", { settings: rest, autostart });
  settings = saved ?? await invoke("get_settings");
  fillFields();
}

for (const field of fields) {
  field.addEventListener("change", () => {
    if (!field.checkValidity()) return;
    const value = field.type === "checkbox" ? field.checked
      : field.type === "number" ? field.valueAsNumber
      : field.value;
    write(field.dataset.key, value);
    save();
  });
}

// Sound -----------------------------------------------------------------------------------------

const sounds = await invoke("list_sounds");
const voices = await invoke("list_voices");
const fileName = (path) => path.split("\\").pop().replace(/\.wav$/i, "");

function option(value, text) {
  const node = el("option", "", text);
  node.value = value;
  return node;
}

$("#voice").replaceChildren(
  option("", "Windows default"),
  ...voices.map(({ id, name }) => option(id, name.replace(/^Microsoft /, ""))),
);
$("#play-voice").addEventListener("click", () => invoke("test_voice", { voice: $("#voice").value }));

function drawSound() {
  const paths = settings.sound && !sounds.includes(settings.sound) ? [settings.sound, ...sounds] : sounds;
  $("#sound").replaceChildren(
    option("", "Windows notification"),
    ...paths.map((path) => option(path, fileName(path))),
    option("browse", "Choose a file…"),
  );
  $("#sound").value = settings.sound;
  $("#sound-note").textContent = settings.sound;
}

$("#sound").addEventListener("change", async () => {
  let path = $("#sound").value;
  if (path === "browse") path = (await attempt("pick_sound")) ?? settings.sound;
  if (path === settings.sound) return drawSound();
  settings.sound = path;
  await save();
  invoke("test_sound", { path });
});
$("#play").addEventListener("click", () => invoke("test_sound", { path: settings.sound }));
$("#clear").addEventListener("click", () => attempt("clear_events"));

// Account ---------------------------------------------------------------------------------------

function drawAccount(account) {
  const ready = account.signed_in && !account.expired;
  let title = "Not signed in";
  let note = account.client_id ? "Your browser will open so you can sign in." : "Import a Google OAuth client first.";
  if (account.signing_in) {
    title = "Waiting for your browser…";
    note = "Finish signing in there.";
  } else if (account.expired) {
    title = "Your sign-in has expired";
    note = "Sign in again to keep getting reminders.";
  } else if (ready) {
    title = "Signed in to Google Calendar";
    note = "";
  }
  if (account.error && !account.signing_in) note = account.error;
  $("#account-title").textContent = title;
  $("#account-note").textContent = note;
  $("#sign-in").hidden = ready || account.signing_in;
  $("#sign-in").disabled = !account.client_id;
  $("#cancel-sign-in").hidden = !account.signing_in;
  $("#sign-out").hidden = !account.signed_in || account.signing_in;
  $("#client-note").textContent = account.client_id ?? "None yet. GMinder needs one of your own to talk to Google.";
  $("#import").textContent = account.client_id ? "Replace…" : "Import file…";
}

$("#sign-in").addEventListener("click", () => attempt("sign_in"));
$("#cancel-sign-in").addEventListener("click", () => attempt("cancel_sign_in"));
$("#sign-out").addEventListener("click", () => attempt("sign_out"));
$("#import").addEventListener("click", () => $("#import-file").click());
$("#import-file").addEventListener("change", async (e) => {
  const [file] = e.target.files;
  if (file) await attempt("import_client", { json: await file.text() });
  e.target.value = "";
});
for (const link of document.querySelectorAll("[data-setup]")) {
  link.addEventListener("click", () => attempt("open_setup_page", { page: link.dataset.setup }));
}

// Calendars -------------------------------------------------------------------------------------

function drawCalendars({ calendars, signed_in }) {
  const list = $("#calendar-list");
  // Redrawing would throw away what's being typed or picked.
  if (list.contains(document.activeElement) && document.activeElement.matches(".name, [type=color]")) return;
  const focused = document.activeElement?.dataset?.calendar;
  $("#add-calendar").hidden = !signed_in;
  if (!calendars.length) {
    const note = signed_in ? "Your calendars will show up here in a moment." : "Sign in to see your calendars.";
    list.replaceChildren(el("p", "line muted", note));
    return;
  }
  list.replaceChildren(...calendars.map((calendar) => {
    const change = (what) => attempt("update_calendar", { id: calendar.id, change: what });
    const line = el("div", "line");

    const color = el("input");
    color.type = "color";
    color.value = calendar.color;
    color.setAttribute("aria-label", `Color of ${calendar.name}`);
    color.addEventListener("change", () => change({ color: color.value }));

    const name = el("input", "name grow");
    name.value = calendar.name;
    name.placeholder = calendar.google_name;
    name.title = "Click to rename; leave empty for the original name";
    name.setAttribute("aria-label", `Name of ${calendar.name}`);
    name.addEventListener("change", () => {
      name.blur();
      change({ name: name.value });
    });
    name.addEventListener("keydown", (e) => {
      if (e.key === "Enter") name.blur();
    });

    line.append(color, name);
    if (calendar.error) line.append(el("span", "bad small", "Couldn't refresh"));
    if (calendar.manual) {
      const remove = el("button", "", "Remove");
      remove.addEventListener("click", () => attempt("remove_calendar", { id: calendar.id }));
      line.append(remove);
    }
    const enabled = el("input");
    enabled.type = "checkbox";
    enabled.checked = calendar.enabled;
    enabled.dataset.calendar = calendar.id;
    enabled.setAttribute("aria-label", `Show ${calendar.name}`);
    enabled.addEventListener("change", () => change({ enabled: enabled.checked }));
    line.append(enabled);
    return line;
  }));
  if (focused) {
    [...list.querySelectorAll("[data-calendar]")].find((n) => n.dataset.calendar === focused)?.focus();
  }
}

$("#add-calendar").addEventListener("submit", async (e) => {
  e.preventDefault();
  await attempt("add_calendar", { id: $("#calendar-id").value });
  if ($("#banner").hidden) $("#calendar-id").value = "";
});

// Start -----------------------------------------------------------------------------------------

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") invoke("close_window");
  else if (e.key === "F5" || (e.key === "r" && e.ctrlKey)) e.preventDefault();
});

settings = await invoke("get_settings");
fillFields();
$("#version").textContent = `Version ${settings.version}` + (settings.build && ` (${settings.build})`);

let first = true;
await start(async (snapshot) => {
  applyColors(snapshot);
  const account = await invoke("get_account");
  drawAccount(account);
  drawCalendars(snapshot);
  if (first) {
    first = false;
    $("#setup").open = !account.client_id;
    showPage(account.signed_in && !account.expired ? "calendars" : "account");
  }
});

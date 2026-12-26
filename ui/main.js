import { $, applyColors, clock, duration, el, empty, invoke, keyOf, renderAgenda, start } from "./common.js";

const list = $("#agenda");
const selected = new Set();
let snapshot;
let anchor = null; // Where a Shift selection starts.

const isDue = (event) => !event.quiet && event.status !== "future";
const chosen = () => snapshot.events.filter((e) => selected.has(keyOf(e)));
const act = (command, args) => invoke(command, args).catch((e) => showBanner(String(e)));

const isActive = (event) => !event.quiet && (event.status === "soon" || event.status === "now");

function draw(next) {
  const wasActive = new Set(snapshot?.events.filter(isActive).map(keyOf));
  snapshot = next;
  applyColors(snapshot);
  const present = new Set(snapshot.events.map(keyOf));
  for (const key of selected) if (!present.has(key)) selected.delete(key);
  if (!present.has(anchor)) anchor = null;
  // When something comes due, the buttons should be about that, not about a future event that
  // was still selected. A due selection stays: the user may be about to act on it.
  const alerted = snapshot.events.some((e) => isActive(e) && !wasActive.has(keyOf(e)));
  if (alerted && !chosen().some(isDue)) selected.clear();
  if (!selected.size) selectFirstDue();
  drawHeader();
  drawAgenda();
  drawCompose();
}

function selectFirstDue() {
  // Only ever something that's due: a second press of Delete must not take out a future event.
  const event = snapshot.events.find(isActive) ?? snapshot.events.find(isDue);
  anchor = event ? keyOf(event) : null;
  if (event) selected.add(anchor);
}

function drawHeader() {
  const due = snapshot.events.filter(isActive).length;
  $("#headline").textContent = due ? `${due} reminder${due === 1 ? "" : "s"}` : "Nothing due";

  const upcoming = snapshot.events.find((e) => !e.quiet && !e.all_day && e.start > Date.now());
  let status = "";
  if (snapshot.syncing) status = "Refreshing…";
  else if (!due && upcoming) status = `Next: ${upcoming.title || "(No title)"} in ${duration(upcoming.start - Date.now())}`;
  else if (snapshot.last_sync) status = `Updated ${clock(snapshot.last_sync)}`;
  $("#status").textContent = status;
  $("#refresh").classList.toggle("busy", snapshot.syncing);
  $("#refresh").disabled = !snapshot.signed_in;
  $("#add").disabled = !snapshot.calendars.some((c) => c.writable);

  if (!snapshot.signed_in) showBanner("Sign in to get reminders.", true);
  else if (snapshot.expired) showBanner("Your Google sign-in has expired. Reminders won't update.", true);
  else if (snapshot.error) showBanner(snapshot.error);
  else $("#banner").hidden = true;
}

function showBanner(text, signIn = false) {
  $("#banner span").textContent = text;
  $("#banner button").hidden = !signIn;
  $("#banner").hidden = false;
}

function drawAgenda() {
  if (snapshot.events.length) {
    renderAgenda(list, snapshot.events, (row, event) => {
      row.id = `event-${snapshot.events.indexOf(event)}`;
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", selected.has(keyOf(event)));
    });
  } else {
    list.replaceChildren(empty("\uE73E", "All clear", "There's nothing coming up."));
  }
  drawActions();
}

function drawActions() {
  for (const row of list.querySelectorAll(".event")) {
    row.setAttribute("aria-selected", selected.has(row.dataset.key));
  }
  const active = [...list.querySelectorAll(".event")].find((r) => r.dataset.key === anchor);
  if (active) list.setAttribute("aria-activedescendant", active.id);
  else list.removeAttribute("aria-activedescendant");
  const events = chosen();
  $("#dismiss").disabled = !events.length;
  $("#dismiss").textContent = events.length > 1 ? `Dismiss ${events.length}` : "Dismiss";
  $("#open").disabled = !(events.length === 1 && events[0].can_open);
  $("#join").hidden = !(events.length === 1 && events[0].can_join);
}

// Selection -------------------------------------------------------------------------------------

function select(key, { toggle = false, extend = false } = {}) {
  const keys = snapshot.events.map(keyOf);
  if (extend && anchor !== null) {
    const [from, to] = [keys.indexOf(anchor), keys.indexOf(key)].sort((a, b) => a - b);
    selected.clear();
    keys.slice(Math.max(from, 0), to + 1).forEach((k) => selected.add(k));
  } else if (toggle) {
    if (!selected.delete(key)) selected.add(key);
    anchor = key;
  } else {
    selected.clear();
    selected.add(key);
    anchor = key;
  }
  drawActions();
}

list.addEventListener("click", (e) => {
  const row = e.target.closest(".event");
  if (row) select(row.dataset.key, { toggle: e.ctrlKey, extend: e.shiftKey });
});
list.addEventListener("dblclick", (e) => {
  if (e.target.closest(".event")) openChosen(false);
});
list.addEventListener("keydown", (e) => {
  const keys = snapshot.events.map(keyOf);
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const at = keys.findLastIndex((k) => selected.has(k));
    const next = at < 0 ? 0 : Math.min(Math.max(at + (e.key === "ArrowDown" ? 1 : -1), 0), keys.length - 1);
    if (keys.length) select(keys[next]);
    list.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  } else if (e.key === "a" && e.ctrlKey) {
    e.preventDefault();
    keys.forEach((k) => selected.add(k));
    drawActions();
  } else if (e.key === "Delete" || e.key === "Backspace") {
    dismissChosen();
  } else if (e.key === "Enter") {
    openChosen(false);
  }
});

// Actions ---------------------------------------------------------------------------------------

function dismissChosen() {
  const keys = chosen().map((e) => [e.calendar_id, e.id]);
  if (keys.length) act("dismiss", { keys });
}

function openChosen(join) {
  const events = chosen();
  if (events.length !== 1) return;
  const [{ calendar_id: calendarId, id }] = events;
  act("open_event", { calendarId, id, join });
}

const snooze = () => act("snooze", { minutes: Number($("#minutes").value) });

$("#dismiss").addEventListener("click", dismissChosen);
$("#open").addEventListener("click", () => openChosen(false));
$("#join").addEventListener("click", () => openChosen(true));
$("#snooze").addEventListener("click", snooze);
$("#minutes").addEventListener("keydown", (e) => {
  if (e.key === "Enter") snooze();
});
$("#refresh").addEventListener("click", () => act("refresh"));
$("#settings").addEventListener("click", () => act("open_window", { name: "settings" }));
$("#banner button").addEventListener("click", () => act("open_window", { name: "settings" }));
$("#add").addEventListener("click", () => showCompose());

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if ($("#compose").hidden) act("close_window");
    else hideCompose();
  } else if (e.key === "F5" || (e.key === "r" && e.ctrlKey)) {
    e.preventDefault(); // Reloading the page would do nothing useful.
    if (snapshot.signed_in) act("refresh");
  } else if (e.key === "n" && e.ctrlKey) {
    e.preventDefault();
    if (!$("#add").disabled) showCompose();
  }
});

// Quick add -------------------------------------------------------------------------------------

function drawCompose() {
  if (snapshot.compose) {
    act("composed");
    showCompose();
  }
}

function showCompose() {
  const calendars = snapshot.calendars.filter((c) => c.writable);
  $("#calendar").replaceChildren(...calendars.map((c) => {
    const option = el("option", "", c.name);
    option.value = c.id;
    option.selected = c.id === snapshot.last_quick_add;
    return option;
  }));
  $("#compose-error").textContent = "";
  $("#compose").hidden = false;
  $("#what").focus();
}

function hideCompose() {
  $("#compose").hidden = true;
  $("#compose").reset();
  list.focus();
}

$("#compose-cancel").addEventListener("click", hideCompose);
$("#compose").addEventListener("submit", async (e) => {
  e.preventDefault();
  const submit = $("#compose .primary");
  submit.disabled = true;
  $("#compose-error").textContent = "";
  let text = $("#what").value;
  const day = $("#date").valueAsDate;
  // Spelled out in English, which Google can't mistake for another day-month order.
  if (day) text += ` ${day.toLocaleDateString("en-US", { dateStyle: "long", timeZone: "UTC" })}`;
  try {
    await invoke("quick_add", { calendarId: $("#calendar").value, text });
    hideCompose();
  } catch (error) {
    $("#compose-error").textContent = error;
  }
  submit.disabled = false;
});

// Start -----------------------------------------------------------------------------------------

function fillSnooze(remembered) {
  const choices = [...new Set([5, 10, 15, 30, 60, 120, 240, remembered])].sort((a, b) => a - b);
  $("#minutes").replaceChildren(...choices.map((minutes) => {
    const text = minutes % 60 ? `${minutes} minutes` : `${minutes / 60} hour${minutes === 60 ? "" : "s"}`;
    const option = el("option", "", text);
    option.value = minutes;
    option.selected = minutes === remembered;
    return option;
  }));
}

await start((next) => {
  if (!snapshot) fillSnooze(next.snooze_minutes);
  draw(next);
});
if ($("#compose").hidden) list.focus();

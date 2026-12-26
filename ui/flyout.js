import { $, applyColors, empty, invoke, renderAgenda, start } from "./common.js";

const list = $("#agenda");

async function go(command, args) {
  await invoke(command, args).catch(console.error);
  await invoke("close_window");
}

$("#open").addEventListener("click", () => go("open_window", { name: "main" }));
$("#add").addEventListener("click", () => go("open_window", { name: "compose" }));
$("#settings").addEventListener("click", () => go("open_window", { name: "settings" }));
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") invoke("close_window");
});

await start((snapshot) => {
  applyColors(snapshot);
  $("#add").disabled = !snapshot.calendars.some((c) => c.writable);
  if (!snapshot.signed_in || snapshot.expired) {
    list.replaceChildren(empty("\uE77B", "Sign in needed", "Open Settings to sign in to Google."));
  } else if (!snapshot.events.length) {
    list.replaceChildren(empty("\uE73E", "All clear", "There's nothing coming up."));
  } else {
    renderAgenda(list, snapshot.events, (row, event) => {
      if (!event.can_open) return;
      row.title = "Open in Google Calendar";
      row.addEventListener("click", () =>
        go("open_event", { calendarId: event.calendar_id, id: event.id, join: false }));
    });
  }
});

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

export { invoke };
export const $ = (selector) => document.querySelector(selector);

/** Makes an element. Text always goes in as text, so an event title can't inject markup. */
export function el(tag, className = "", text = "") {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const time = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const date = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric" });
const weekday = new Intl.DateTimeFormat(undefined, { weekday: "long" });
const monthDay = new Intl.DateTimeFormat(undefined, { month: "long", day: "numeric" });

const midnight = (t) => new Date(t).setHours(0, 0, 0, 0);
// Rounded, because a day with a clock change isn't 24 hours long.
const daysFromToday = (t) => Math.round((midnight(t) - midnight(Date.now())) / DAY);

export const clock = (t) => time.format(t);

export function duration(ms) {
  const minutes = Math.round(ms / MINUTE);
  if (minutes < 60) return `${minutes} min`;
  if (minutes < 24 * 60) {
    const rest = minutes % 60;
    return `${Math.floor(minutes / 60)} h${rest ? ` ${rest} min` : ""}`;
  }
  const days = Math.round(minutes / (24 * 60));
  return `${days} day${days === 1 ? "" : "s"}`;
}

function range(event) {
  if (event.all_day) {
    // An all-day event ends at midnight after its last day.
    const last = event.end - DAY / 2;
    const single = midnight(last) <= event.start;
    return single ? "All day" : `${date.format(event.start)} – ${date.format(last)}`;
  }
  const sameDay = midnight(event.start) === midnight(Math.max(event.start, event.end - 1));
  const end = sameDay ? time.format(event.end) : `${date.format(event.end)}, ${time.format(event.end)}`;
  return event.end > event.start ? `${time.format(event.start)} – ${end}` : time.format(event.start);
}

export function relative(event) {
  const now = Date.now();
  if (event.status === "past") return "Ended";
  if (event.all_day) return event.status === "now" ? "Today" : "";
  if (event.status === "now") {
    const gone = now - event.start;
    return gone < MINUTE ? "Now" : `Started ${duration(gone)} ago`;
  }
  const left = event.start - now;
  if (event.status !== "soon" && daysFromToday(event.start) > 0) return "";
  return `In ${duration(Math.max(left, MINUTE))}`;
}

/** The day heading an event belongs under. */
function heading(event) {
  const started = daysFromToday(event.start);
  if (event.status === "past" && started < 0) return ["Earlier", ""];
  const days = event.status === "now" ? Math.max(started, 0) : started;
  const day = days === started ? event.start : Date.now();
  if (days === 0) return ["Today", `${weekday.format(day)}, ${monthDay.format(day)}`];
  if (days === 1) return ["Tomorrow", `${weekday.format(day)}, ${monthDay.format(day)}`];
  return [`${weekday.format(day)}, ${monthDay.format(day)}`, `In ${days} days`];
}

export const keyOf = (event) => JSON.stringify([event.calendar_id, event.id]);

/** Fills `list` with day headings and events, keeping its scroll position. */
export function renderAgenda(list, events, decorate) {
  const scroll = list.scrollTop;
  const groups = new Map();
  for (const event of events) {
    const [name, note] = heading(event);
    if (!groups.has(name)) groups.set(name, { note, events: [] });
    groups.get(name).events.push(event);
  }
  const nodes = [];
  for (const [name, group] of groups) {
    const day = el("div", "day");
    day.append(el("h2", "", name), el("span", "muted", group.note));
    nodes.push(day);
    for (const event of group.events) {
      const row = el("div", `event ${event.quiet ? "quiet" : event.status}`);
      row.style.setProperty("--calendar", event.color);
      row.dataset.key = keyOf(event);
      const meta = [event.declined && "Declined", range(event), event.location, event.calendar].filter(Boolean).join("  ·  ");
      row.append(
        el("span", "bar"),
        el("span", "title clip", event.title || "(No title)"),
        el("span", "when", relative(event)),
        el("span", "meta clip", meta),
      );
      decorate(row, event);
      nodes.push(row);
    }
  }
  list.replaceChildren(...nodes);
  list.scrollTop = scroll;
}

export function empty(icon, title, note) {
  const box = el("div", "empty");
  box.append(el("span", "icon", icon), el("strong", "", title), el("span", "small", note));
  return box;
}

export function applyColors(snapshot) {
  const root = document.documentElement.style;
  root.setProperty("--soon", snapshot.soon_color);
  root.setProperty("--now", snapshot.now_color);
  if (snapshot.accent) {
    const [light, dark] = snapshot.accent;
    root.setProperty("--accent", `light-dark(${light}, ${dark})`);
    root.setProperty("--on-accent", `light-dark(${textOn(light)}, ${textOn(dark)})`);
  }
}

/** Black or white, whichever reads better on a `#rrggbb` color (WCAG contrast). */
function textOn(color) {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(color.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 ? "#111" : "#fff";
}

/** Draws now and on every change, then lets the window appear. */
export async function start(draw) {
  document.addEventListener("contextmenu", (e) => {
    if (!e.target.closest("input")) e.preventDefault();
  });
  let queue = Promise.resolve();
  const update = () => {
    // One at a time, so an older snapshot can never overwrite a newer one.
    queue = queue.then(async () => draw(await invoke("snapshot"))).catch(console.error);
    return queue;
  };
  await listen("changed", update);
  await update();
  await invoke("ui_ready");
}

// Checks that the windows work and nothing is cut off. Makes no sound: it never presses play.
import { mkdir, writeFile } from "node:fs/promises";
import { page, sleep } from "./page.mjs";

let failed = false;
function check(what, ok, detail = "") {
  console.log(ok ? "ok  " : "FAIL", what, detail);
  failed ||= !ok;
}

const shots = new URL("../../target/hidden/", import.meta.url);
await mkdir(shots, { recursive: true });

const main = await page("main.html");
const headline = await main.run(`document.querySelector("#headline").textContent`);
check("the reminder window lists events", /reminder/.test(headline), headline);
await writeFile(new URL("reminders.png", shots), await main.screenshot());

await main.run(`window.__TAURI__.core.invoke("open_window", { name: "settings" })`);
const settings = await page("settings.html");
// A real client ID is long, and once stretched the page.
await settings.run(`window.__TAURI__.core.invoke("import_client", { json: JSON.stringify({
  installed: { client_id: "123456789012-${"x".repeat(32)}.apps.googleusercontent.com", client_secret: "x" },
}) })`);
await sleep(800);
for (const name of ["account", "calendars", "alerts", "general", "about"]) {
  const wide = await settings.run(`(() => {
    document.querySelector("[data-page=${name}]").click();
    const main = document.querySelector("main");
    return main.scrollWidth - main.clientWidth;
  })()`);
  check(`settings, ${name}: nothing is cut off`, wide <= 0);
  await writeFile(new URL(`settings-${name}.png`, shots), await settings.screenshot());
}

const version = await settings.run(`document.querySelector("#version").textContent`);
check("About shows the version and build", /^Version \d+\.\d+\.\d+ \(\w{7,}, /.test(version), version);

const declined = `document.querySelector("[data-key=alert_declined]")`;
await settings.run(`${declined}.click()`);
await sleep(800);
await settings.run(`location.reload()`);
const reloaded = await page("settings.html");
check("a changed setting is kept", await reloaded.run(`${declined}.checked`));

process.exit(failed ? 1 : 0);

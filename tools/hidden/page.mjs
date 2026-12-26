// Talks to the app's pages over the WebView2 debugging port that run.py opens.

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Waits for a page, such as "settings.html", and connects to it. */
export async function page(name) {
  for (let tries = 0; tries < 60; tries++) {
    const pages = await fetch("http://127.0.0.1:9444/json").then((r) => r.json()).catch(() => []);
    const target = pages.find((p) => p.url.includes(name));
    if (target) return connect(target);
    await sleep(250);
  }
  throw new Error(`${name} never opened`);
}

async function connect(target) {
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  const waiting = new Map();
  let last = 0;
  socket.onmessage = ({ data }) => {
    const reply = JSON.parse(data);
    waiting.get(reply.id)?.(reply);
    waiting.delete(reply.id);
  };
  const call = (method, params) =>
    new Promise((resolve) => {
      waiting.set(++last, resolve);
      socket.send(JSON.stringify({ id: last, method, params }));
    });
  await sleep(1200); // Let the page's own script finish.
  return {
    /** Runs JavaScript in the page and returns its value. */
    async run(expression) {
      const { result } = await call("Runtime.evaluate", {
        expression,
        awaitPromise: true,
        returnByValue: true,
      });
      if (result.exceptionDetails) throw new Error(JSON.stringify(result.exceptionDetails));
      return result.result.value;
    },
    /** Returns a PNG of the page. */
    async screenshot() {
      const { result } = await call("Page.captureScreenshot", { format: "png" });
      return Buffer.from(result.data, "base64");
    },
  };
}

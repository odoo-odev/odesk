// Odesk's page in a headless Firefox, driven over WebDriver BiDi: no package to install.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";

const HERE = import.meta.dirname;
const UI = path.join(HERE, "..", "..", "ui");
const TYPES = {
  ".js": "text/javascript",
  ".css": "text/css",
  ".html": "text/html",
  ".svg": "image/svg+xml",
  ".json": "application/json",
};
const START_TIMEOUT = 60_000;

// Nothing but the page under test: no request of Firefox's own.
const PREFS = {
  "network.proxy.type": 0,
  "network.captive-portal-service.enabled": false,
  "network.connectivity-service.enabled": false,
  "browser.startup.homepage": "about:blank",
  "browser.startup.page": 0,
  "browser.startup.homepage_override.mstone": "ignore",
  "startup.homepage_welcome_url": "about:blank",
  "browser.newtabpage.enabled": false,
  "services.settings.server": "data:,#remote-settings-dummy/v1",
  "toolkit.telemetry.server": "",
  "datareporting.policy.dataSubmissionEnabled": false,
  "app.normandy.enabled": false,
  "browser.safebrowsing.malware.enabled": false,
  "browser.safebrowsing.phishing.enabled": false,
  "browser.region.network.url": "",
  "dom.push.connection.enabled": false,
  "extensions.update.enabled": false,
  "extensions.systemAddon.update.enabled": false,
  "media.gmp-manager.updateEnabled": false,
};

function servePage() {
  const server = createServer((req, res) => {
    const name = req.url === "/" ? "/index.html" : decodeURI(req.url.split("?")[0]);
    const file = name === "/stub.js" ? path.join(HERE, "stub.js") : path.join(UI, path.normalize(name));
    if (!existsSync(file)) return res.writeHead(404).end();
    let body = readFileSync(file);
    if (name === "/index.html") body = body.toString().replace("<head>", '<head><script src="/stub.js"></script>');
    res.writeHead(200, { "content-type": TYPES[path.extname(file)] || "application/octet-stream" }).end(body);
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

/** Starts Firefox; the address it listens on is read from its output, so no port is fixed. */
function startFirefox(profile) {
  const args = ["--headless", "--no-remote", "--profile", profile, "--remote-debugging-port", "0"];
  const firefox = spawn(process.env.FIREFOX || "firefox", [...args, "--width", "1300", "--height", "850"], {
    stdio: ["ignore", "ignore", "pipe"],
  });
  const address = new Promise((resolve, reject) => {
    let output = "";
    const timer = setTimeout(() => reject(new Error(`Firefox did not start:\n${output}`)), START_TIMEOUT);
    firefox.on("error", reject);
    firefox.on("exit", (code) => reject(new Error(`Firefox stopped (${code}):\n${output}`)));
    firefox.stderr.on("data", (data) => {
      output += data;
      const found = /WebDriver BiDi listening on (ws:\/\/\S+)/.exec(output);
      if (!found) return;
      clearTimeout(timer);
      resolve(found[1]);
    });
  });
  return { firefox, address };
}

async function connect(address) {
  const socket = new WebSocket(`${address}/session`);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = () => reject(new Error("Firefox refused the connection"));
  });
  const waiting = new Map();
  let last = 0;
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    const pending = waiting.get(message.id);
    waiting.delete(message.id);
    if (message.type === "error") pending?.reject(new Error(`${message.error}: ${message.message}`));
    else pending?.resolve(message.result);
  };
  return (method, params) =>
    new Promise((resolve, reject) => {
      waiting.set(++last, { resolve, reject });
      socket.send(JSON.stringify({ id: last, method, params }));
    });
}

export async function openOdesk() {
  const server = await servePage();
  const profile = mkdtempSync(path.join(tmpdir(), "odesk-ui-"));
  const prefs = Object.entries(PREFS).map(([key, value]) => `user_pref("${key}", ${JSON.stringify(value)});`);
  writeFileSync(path.join(profile, "user.js"), prefs.join("\n"));
  const { firefox, address } = startFirefox(profile);
  const close = async () => {
    const gone = new Promise((resolve) => firefox.once("exit", resolve));
    if (firefox.exitCode === null && firefox.kill()) await gone;
    server.closeAllConnections();
    server.close();
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  };
  try {
    const send = await connect(await address);
    await send("session.new", { capabilities: {} });
    const { context } = (await send("browsingContext.getTree", {})).contexts[0];

    /** Runs `fn` in the page, where app.js's own functions are in scope; gives back what it returns. */
    const run = async (fn, ...args) => {
      const expression = `(async () => JSON.stringify(await (${fn})(...${JSON.stringify(args)})))()`;
      const answer = await send("script.evaluate", { expression, target: { context }, awaitPromise: true });
      if (answer.type === "exception") throw new Error(`In the page: ${answer.exceptionDetails.text}`);
      return answer.result.value === undefined ? undefined : JSON.parse(answer.result.value);
    };

    /** A fresh page, once Odesk has started. */
    const load = async () => {
      const url = `http://127.0.0.1:${server.address().port}/`;
      await send("browsingContext.navigate", { context, url, wait: "complete" });
      await run(async () => {
        const started = () => window.calls.some(([cmd]) => cmd === "setup_plan");
        for (let i = 0; i < 100 && !started(); i++) await new Promise((resolve) => setTimeout(resolve, 100));
        if (!started()) throw new Error(`Odesk did not start: ${window.errs.join("; ") || "no error"}`);
      });
    };
    /** A real double-click at this point of the window; `dragTo`: the second one held up to there. */
    const doubleClick = async ({ x, y }, dragTo) => {
      const move = (to) => ({ type: "pointerMove", x: Math.round(to.x), y: Math.round(to.y) });
      const [down, up] = ["pointerDown", "pointerUp"].map((type) => ({ type, button: 0 }));
      const actions = [move({ x, y }), down, up, down, ...(dragTo ? [move(dragTo)] : []), up];
      await send("input.performActions", { context, actions: [{ type: "pointer", id: "mouse", actions }] });
      await send("input.releaseActions", { context });
    };
    /** A picture of the window, to look at a screen while working on it. */
    const shot = async (file) => {
      const { data } = await send("browsingContext.captureScreenshot", { context });
      writeFileSync(file, Buffer.from(data, "base64"));
    };
    return { run, load, close, shot, doubleClick };
  } catch (error) {
    await close();
    throw error;
  }
}

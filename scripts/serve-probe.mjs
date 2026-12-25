// A probe for Tailscale Serve: shows which identity headers arrive and sends
// one event a second, so a person can see whether events come through one by
// one. It holds no data, listens on 127.0.0.1 only and writes nothing to disk.
// docs/phone-companion-setup.md says how to use it.
//
//   node scripts/serve-probe.mjs [--port 47616] [--show-login]
import { createServer } from "node:http";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const HOST = "127.0.0.1";
const DEFAULT_PORT = 47616;
const EVENTS = 600; // ten minutes at one a second
const MAX_STREAMS = 4;
/** The guide's forged value. ".invalid" is reserved, so no real login has it. */
const FORGED = "example.invalid";
const LOGIN = "tailscale-user-login";
const SHOWN = [
  LOGIN,
  "tailscale-user-name",
  "tailscale-user-profile-pic",
  "tailscale-app-capabilities",
  "x-forwarded-for",
  "x-forwarded-host",
  "x-forwarded-proto",
];

/**
 * What arrived, safe to paste in public: only whether a header is there, and
 * whether it carries the guide's forged value. `showLogin` adds the login.
 */
export function identity(request, showLogin = false) {
  return Object.fromEntries(
    SHOWN.map((name) => {
      const values = [];
      for (let i = 0; i < request.rawHeaders.length; i += 2)
        if (request.rawHeaders[i].toLowerCase() === name)
          values.push(request.rawHeaders[i + 1]);
      if (!values.length) return [name, "absent"];
      const notes = ["present"];
      if (values.length > 1) notes.push(`sent ${values.length} times`);
      if (values.some((value) => value.includes(FORGED)))
        notes.push("FORGED VALUE");
      if (name === LOGIN && showLogin) notes.push(JSON.stringify(values));
      return [name, notes.join(", ")];
    }),
  );
}

/**
 * Judges arrival times in milliseconds. Also runs in the page, so it may not
 * use anything outside itself.
 */
export function judge(times) {
  const gaps = times.slice(1).map((time, i) => time - times[i]);
  const together = gaps.filter((gap) => gap < 250).length;
  const longest = gaps.length ? Math.round(Math.max(...gaps)) : 0;
  let verdict = "Too early to say";
  if (gaps.length >= 5) {
    verdict = "Arriving one by one";
    if (together > gaps.length / 20 || longest > 5000)
      verdict = "Arriving in batches or with long gaps";
  }
  return { received: times.length, together, longest, verdict };
}

const PAGE = `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>Serve probe</title>
<h1>Serve probe</h1>
<p>Keep this page open and the screen on until it says it is finished.</p>
<h2>Events</h2>
<pre id="events">Connecting</pre>
<h2>Identity headers</h2>
<pre id="identity">Loading</pre>
<script src="/probe.js"></script>
</html>
`;
const SCRIPT = `"use strict";
${judge}
const show = (id, text) => (document.getElementById(id).textContent = text);
const lines = (object) =>
  Object.entries(object).map(([key, value]) => key + ": " + value).join("\\n");
fetch("/identity").then((r) => r.json()).then(
  (seen) => show("identity", lines(seen)),
  () => show("identity", "Could not be loaded"),
);
const times = [];
let state = "running";
let hidden = document.hidden;
let missing = 0;
let last = 0;
const update = () => show("events", lines({
  state, ...judge(times), missing,
  valid: hidden ? "no, the page was in the background" : "yes",
}));
document.addEventListener("visibilitychange", () => {
  // Leaving the page after the end changes nothing.
  if (document.hidden && state === "running") hidden = true;
  update();
});
const source = new EventSource("/events");
source.onmessage = (event) => {
  times.push(performance.now());
  const number = Number(event.data);
  missing += number - last - 1;
  last = number;
  update();
};
source.addEventListener("end", () => {
  state = "finished";
  source.close();
  update();
});
source.onerror = () => {
  // No silent reconnect: a dropped stream is a result.
  state = "the connection dropped";
  source.close();
  update();
};
`;

/** Calls `tick` every second until the returned function is called. */
function everySecond(tick) {
  const timer = setInterval(tick, 1000);
  return () => clearInterval(timer);
}

export function createProbe({
  showLogin = false,
  events = EVENTS,
  every = everySecond,
  log = console.log,
} = {}) {
  let streams = 0;

  function stream(request, response) {
    if (streams >= MAX_STREAMS)
      return send(response, 503, "text/plain", "Too many open streams.\n");
    streams += 1;
    let sent = 0;
    response.writeHead(200, headers("text/event-stream"));
    const tick = () => {
      sent += 1;
      response.write(`data: ${sent}\n\n`);
      if (sent === events) {
        stop();
        response.end("event: end\ndata: end\n\n");
      }
    };
    const stop = every(tick);
    response.on("close", () => {
      stop();
      streams -= 1;
      log(
        `  stream closed after ${sent} of ${events} events${sent < events ? ", before the end" : ""}`,
      );
    });
    tick();
  }

  const routes = {
    "/": (_, response) => send(response, 200, "text/html", PAGE),
    "/probe.js": (_, response) =>
      send(response, 200, "text/javascript", SCRIPT),
    "/identity": (request, response) =>
      send(
        response,
        200,
        "application/json",
        `${JSON.stringify(identity(request, showLogin), null, 2)}\n`,
      ),
    "/events": stream,
  };

  return createServer({ maxHeaderSize: 16384 }, (request, response) => {
    // Only names from the list are printed, never what the client asked for.
    const known = Object.hasOwn(routes, request.url);
    const time = new Date().toISOString().slice(11, 19);
    if (!known || request.method !== "GET") {
      log(`${time} refused a request that is not on the route list`);
      const status = known ? 405 : 404;
      return send(response, status, "text/plain", "Not available.\n");
    }
    log(`${time} GET ${request.url}`);
    if (request.url === "/identity" || request.url === "/events")
      for (const [name, value] of Object.entries(identity(request, showLogin)))
        log(`  ${name}: ${value}`);
    routes[request.url](request, response);
  });
}

function headers(type) {
  return {
    "Content-Type": `${type}; charset=utf-8`,
    "Cache-Control": "no-store",
    "Content-Security-Policy":
      "default-src 'none'; script-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    "Referrer-Policy": "no-referrer",
    "X-Content-Type-Options": "nosniff",
  };
}
function send(response, status, type, body) {
  // The connection is closed after a refusal, so an unread body goes nowhere.
  const close = status >= 400 ? { Connection: "close" } : {};
  response.writeHead(status, { ...headers(type), ...close });
  response.end(body);
}

/** Listens on loopback only. There is no option for another address. */
export function listen(server, port = DEFAULT_PORT) {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, HOST, () => resolve(server.address()));
  });
}

export function options(args) {
  const { values } = parseArgs({
    args,
    options: {
      port: { type: "string", default: String(DEFAULT_PORT) },
      "show-login": { type: "boolean", default: false },
    },
  });
  const port = Number(values.port);
  if (!/^\d+$/.test(values.port) || port < 1024 || port > 65535)
    throw new Error("--port must be a number from 1024 to 65535.");
  return { port, showLogin: values["show-login"] };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  try {
    const { port, showLogin } = options(process.argv.slice(2));
    const server = createProbe({ showLogin });
    await listen(server, port);
    console.log(`Serve probe on http://${HOST}:${port}. Press Ctrl+C to stop.`);
    if (showLogin)
      console.log("Logins are shown: do not paste this output in public.");
    process.on("SIGINT", () => {
      server.close();
      server.closeAllConnections();
    });
  } catch (error) {
    console.error(
      error.code === "EADDRINUSE"
        ? "That port is in use. Choose another with --port."
        : error.message,
    );
    process.exitCode = 1;
  }
}

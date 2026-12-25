// A probe for Tailscale Serve: shows which identity headers arrive, sends one
// event a second, so a person can see whether events come through one by one,
// and says whether a slow upload arrives as it is sent. It holds no data, listens on 127.0.0.1 only and writes nothing to disk.
// docs/phone-companion-setup.md says how to use it.
//
//   node scripts/serve-probe.mjs [--port 47616] [--show-login]
//   node scripts/serve-probe.mjs --upload-to <address of a running probe>
import { once } from "node:events";
import { createServer, request as httpRequest } from "node:http";
import { request as httpsRequest } from "node:https";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const HOST = "127.0.0.1";
const DEFAULT_PORT = 47616;
const EVENTS = 600; // ten minutes at one a second
const MAX_STREAMS = 4;
const MAX_UPLOAD = 256 * 1024;
const UPLOAD_MS = 60_000;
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

/**
 * Judges an upload that takes several seconds to send, by when its parts
 * arrived. If Serve waits for all of it, they come at once.
 */
export function judgeUpload(arrivals) {
  const bytes = arrivals.reduce((sum, part) => sum + part.bytes, 0);
  const took = arrivals.length
    ? Math.round(arrivals.at(-1).at - arrivals[0].at)
    : 0;
  const verdict =
    took >= 3000
      ? "Passed on as it arrived"
      : "Arrived all at once: held until it was complete, or not sent slowly";
  return { bytes, parts: arrivals.length, milliseconds: took, verdict };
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
  now = () => performance.now(),
  log = console.log,
} = {}) {
  let streams = 0;
  let uploads = 0;

  /** Counts what arrives and keeps none of it. */
  function upload(request, response) {
    if (uploads >= MAX_STREAMS)
      return send(response, 503, "text/plain", "Too many uploads.\n");
    uploads += 1;
    const arrivals = [];
    let bytes = 0;
    const timer = setTimeout(() => request.destroy(), UPLOAD_MS);
    request.on("data", (chunk) => {
      arrivals.push({ at: now(), bytes: chunk.length });
      bytes += chunk.length;
      if (bytes > MAX_UPLOAD && !response.headersSent) {
        log("  the upload was too large");
        send(response, 413, "text/plain", "Too large.\n");
      }
    });
    request.on("end", () => {
      if (response.headersSent) return;
      const result = judgeUpload(arrivals);
      for (const [name, value] of Object.entries(result))
        log(`  ${name}: ${value}`);
      const body = `${JSON.stringify(result, null, 2)}\n`;
      send(response, 200, "application/json", body);
    });
    request.on("error", () => {});
    request.on("close", () => {
      clearTimeout(timer);
      uploads -= 1;
      if (!request.complete)
        log(`  the upload was cut off after ${bytes} bytes`);
    });
  }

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
    if (request.url === "/upload" && request.method === "POST") {
      log(`${time} POST /upload`);
      return upload(request, response);
    }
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

/**
 * Sends eight parts, one a second, to a probe and returns what it saw. curl
 * can't do this: with --limit-rate it sends a small body at once and waits.
 */
export async function uploadSlowly(address, pause = 1000) {
  const url = new URL("/upload", address);
  const loopback = url.protocol === "http:" && url.hostname === HOST;
  const tailnet = url.protocol === "https:" && url.hostname.endsWith(".ts.net");
  if (!loopback && !tailnet)
    throw new Error(
      `--upload-to takes http://${HOST}:<port> or an https address ending in .ts.net.`,
    );
  const parts = 8;
  const part = "x".repeat(1024);
  const sent = (loopback ? httpRequest : httpsRequest)(url, {
    method: "POST",
    headers: { "Content-Length": parts * part.length },
  });
  const answered = once(sent, "response");
  // A refusal can come before everything was sent.
  let over = false;
  answered.then(
    () => (over = true),
    () => (over = true),
  );
  for (let i = 0; i < parts && !over; i++) {
    if (i) await new Promise((resolve) => setTimeout(resolve, pause));
    sent.write(part);
  }
  sent.end();
  const [response] = await answered;
  let body = "";
  for await (const chunk of response) body += chunk;
  if (response.statusCode !== 200)
    throw new Error(`The probe answered ${response.statusCode}.`);
  return JSON.parse(body);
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
      "upload-to": { type: "string" },
    },
  });
  const port = Number(values.port);
  if (!/^\d+$/.test(values.port) || port < 1024 || port > 65535)
    throw new Error("--port must be a number from 1024 to 65535.");
  return {
    port,
    showLogin: values["show-login"],
    uploadTo: values["upload-to"],
  };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  try {
    const { port, showLogin, uploadTo } = options(process.argv.slice(2));
    if (uploadTo) {
      console.log("Sending 8 parts, one a second.");
      console.log(await uploadSlowly(uploadTo));
      process.exit();
    }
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

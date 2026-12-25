import { test } from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { request } from "node:http";
import { createProbe, judge, listen, options } from "./serve-probe.mjs";

// Loopback only. This shows what the probe does with what it receives; it
// says nothing about what Tailscale Serve sends, strips or buffers.

/** A running probe whose clock the test moves by hand. */
async function start(t, settings = {}) {
  const printed = [];
  const ticks = new Set();
  const every = (tick) => {
    ticks.add(tick);
    return () => ticks.delete(tick);
  };
  const server = createProbe({
    every,
    log: (line) => printed.push(line),
    ...settings,
  });
  const { address, port } = await listen(server, 0);
  t.after(() => {
    server.close();
    server.closeAllConnections();
  });
  const open = async (path, { method = "GET", headers = {} } = {}) => {
    const sent = request({ host: address, port, path, method, headers });
    sent.on("error", () => {});
    sent.end();
    const [response] = await once(sent, "response");
    response.setEncoding("utf8");
    return response;
  };
  const get = async (path, init) => {
    const response = await open(path, init);
    let body = "";
    for await (const chunk of response) body += chunk;
    return { status: response.statusCode, headers: response.headers, body };
  };
  const tick = () => [...ticks].forEach((next) => next());
  return { address, printed, ticks, tick, open, get };
}
const personal = {
  "Tailscale-User-Login": "ada@example.com",
  "Tailscale-User-Name": "Ada Example",
  "Tailscale-User-Profile-Pic": "https://example.com/ada.png",
  "X-Forwarded-For": "100.64.0.7",
  "X-Forwarded-Host": "studio.yak-bebop.ts.net:7443",
};

test("listens on loopback", async (t) => {
  const probe = await start(t);
  assert.equal(probe.address, "127.0.0.1");
});

test("answers its fixed routes and nothing else", async (t) => {
  const probe = await start(t);
  for (const path of ["/", "/probe.js", "/identity"]) {
    const { status, headers } = await probe.get(path);
    assert.equal(status, 200, path);
    assert.equal(headers["cache-control"], "no-store");
    assert.match(headers["content-security-policy"], /default-src 'none'/);
    assert.equal(headers["access-control-allow-origin"], undefined);
  }
  for (const path of ["/secret-name", "/identity?a=1", "/__proto__", "/../"])
    assert.equal((await probe.get(path)).status, 404, path);
  assert.equal((await probe.get("/", { method: "POST" })).status, 405);
  assert.doesNotMatch(probe.printed.join("\n"), /secret-name|__proto__/);
});

test("hides who is asking, on the page and in the terminal", async (t) => {
  const probe = await start(t);
  const { body } = await probe.get("/identity", { headers: personal });
  const seen = JSON.parse(body);
  assert.equal(seen["tailscale-user-login"], "present");
  assert.equal(seen["tailscale-app-capabilities"], "absent");
  for (const output of [body, probe.printed.join("\n")])
    assert.doesNotMatch(output, /ada|100\.64|studio|yak-bebop/i);
});

test("shows only the login when asked to", async (t) => {
  const probe = await start(t, { showLogin: true });
  const { body } = await probe.get("/identity", { headers: personal });
  assert.match(body, /ada@example\.com/);
  assert.doesNotMatch(body, /Ada Example|ada\.png|100\.64|studio/);
});

test("a forged header reaches the probe over loopback and is marked", async (t) => {
  // Nothing strips it here: any program on the computer can do this, which is
  // why the login may never count as proof.
  const probe = await start(t);
  const forge = async (login) =>
    JSON.parse(
      (
        await probe.get("/identity", {
          headers: { "Tailscale-User-Login": login },
        })
      ).body,
    )["tailscale-user-login"];
  assert.equal(await forge("forged@example.invalid"), "present, FORGED VALUE");
  assert.equal(
    await forge(["forged@example.invalid", "ada@example.com"]),
    "present, sent 2 times, FORGED VALUE",
  );
});

test("sends each event when it happens, then ends", async (t) => {
  const probe = await start(t, { events: 3 });
  const response = await probe.open("/events");
  assert.match(response.headers["content-type"], /^text\/event-stream/);
  const chunks = response[Symbol.asyncIterator]();
  // The next event is sent only after this one has arrived.
  assert.equal((await chunks.next()).value, "data: 1\n\n");
  probe.tick();
  assert.equal((await chunks.next()).value, "data: 2\n\n");
  probe.tick();
  let rest = "";
  for await (const chunk of chunks) rest += chunk;
  assert.equal(rest, "data: 3\n\nevent: end\ndata: end\n\n");
  assert.equal(probe.ticks.size, 0);
});

test("limits open streams and stops one when its reader leaves", async (t) => {
  const probe = await start(t);
  const open = [];
  for (let i = 0; i < 4; i++) open.push(await probe.open("/events"));
  assert.equal((await probe.get("/events")).status, 503);
  open[0].destroy();
  while (probe.ticks.size > 3)
    await new Promise((resolve) => setImmediate(resolve));
  assert.match(probe.printed.at(-1), /closed after 1 of 600 .*before the end/);
  assert.equal((await probe.open("/events")).statusCode, 200);
});

test("tells single events from batches and gaps", () => {
  const steady = Array.from({ length: 60 }, (_, i) => i * 1000);
  assert.equal(judge([]).verdict, "Too early to say");
  assert.equal(judge(steady).verdict, "Arriving one by one");
  const batches = steady.map((time) => Math.floor(time / 4000) * 4000);
  assert.match(judge(batches).verdict, /batches/);
  const stalled = steady.map((time, i) => (i < 30 ? time : time + 9000));
  assert.match(judge(stalled).verdict, /long gaps/);
});

test("the page's script is valid and carries the same judgement", async (t) => {
  const probe = await start(t);
  const { body } = await probe.get("/probe.js");
  assert.doesNotThrow(() => new Function(body));
  assert.ok(body.includes(judge.toString()));
});

test("takes a port and nothing that would widen its reach", () => {
  assert.deepEqual(options([]), { port: 47616, showLogin: false });
  assert.deepEqual(options(["--port", "5000", "--show-login"]), {
    port: 5000,
    showLogin: true,
  });
  for (const bad of ["80", "70000", "1e4", ""])
    assert.throws(() => options([`--port=${bad}`]), /--port/, bad);
  assert.throws(() => options(["--host", "0.0.0.0"]));
});

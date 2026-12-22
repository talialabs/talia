// Two servers link, are listed, survive a restart and unlink. Every step's
// answer is written down with ids, times, ports and secrets replaced.
//   links.mjs <linking side> <linked side> [output file]    (upstream | talia)
// With two upstream servers the output is the fixture `links.json`.
import { mkdtempSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";

import { freePort, killEverything } from "../../../../parity/lib/run/server.mjs";
import { recorder, start } from "./servers.mjs";

const [linking, linked, output] = process.argv.slice(2);
const dir = mkdtempSync(path.join(tmpdir(), "talia-links-"));
const steps = [];
const names = new Map();
const nameOf = (text, name) => text && names.set(text, name);
/** Replaces what differs between two runs. */
function normal(value) {
  let text = JSON.stringify(value);
  for (const [found, name] of names) text = text.replaceAll(found, name);
  return JSON.parse(
    text
      .replace(/\d{4}-\d\d-\d\dT[\d:.]+Z/g, "<time>")
      .replace(/(\\?")[23456789A-HJ-NP-Z]{12}(\\?")/g, "$1<code>$2")
      .replace(/eyJ[\w-]+\.[\w-]{43}/g, "<token>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g, "<uuid>")
      .replace(/(expires_in\\?":)\d+/g, "$10")
      .replace(/(state=|state\\?":\\?")[\w-]{22}/g, "$1<state>")
      .replace(/(code=|code_verifier=)[\w-]{43}/g, "$1<grant>")
      .replace(/(code_challenge\\?":\\?")[\w-]{43}/g, "$1<challenge>"),
  );
}
const step = (name, value) => {
  steps.push({ step: name, answer: normal(value) });
  return value;
};

const sides = [];
let wire;
let stray;
try {
  // Startup pairing tokens are not what a link takes; make the codes here.
  const a = await start(linking, dir, "left");
  sides.push(a);
  const b = await start(linked, dir, "right");
  sides.push(b);
  wire = await recorder(b.port);
  nameOf(a.descriptor.environmentId, "<left>");
  nameOf(b.descriptor.environmentId, "<right>");
  nameOf(String(wire.port), "<wire>");
  nameOf(String(a.port), "<left port>");
  nameOf(String(b.port), "<right port>");
  const closed = await freePort();
  nameOf(String(closed), "<closed>");
  const right = { environmentId: b.descriptor.environmentId };
  const access = async (body) => (await b.post("/api/auth/pairing-token", body)).body.credential;
  const flags = (side) =>
    Object.fromEntries(
      Object.entries(side.descriptor.capabilities).filter(([name]) => /peerLink|linkFence|linkClient|linkPairing|mcpModeLimit/.test(name)),
    );
  step("what the left one says it can do", flags(a));
  step("what the right one says it can do", flags(b));
  const link = (extra) => a.call("peerLinks.link", { url: wire.origin, access: "full-access", ...extra });

  step("list, without links", await a.call("peerLinks.list", {}));
  step("link with an unknown code", await link({ pairingCode: "ABCDEFGH2345" }));
  step("link with an app approval code", await link({ pairingCode: "FULL-ABCDEFGH2345" }));
  const narrow = await access({ scopes: ["orchestration:read"] });
  step("link with a code of too few scopes", await link({ pairingCode: narrow }));
  step("the same code for less access", await link({ pairingCode: narrow, access: "read-only" }));
  step("a code with less than full access hands out no client", await a.call("peerLinks.pairClient", right));

  step("a code for a link", await b.post("/api/auth/pairing-token", { access: "auto", purpose: "peer-link", label: "for left" }));
  step("a code for a link without an access", await b.post("/api/auth/pairing-token", { purpose: "peer-link" }));
  const auto = await access({ access: "auto", purpose: "peer-link" });
  step("a link's code for another access", await link({ pairingCode: auto, access: "full-access" }));
  step("a link's code signs in no browser", (await b.post("/api/auth/browser-session", { credential: auto }, { anonymous: true })).status);
  step("a link's code, typed in groups", await link({ pairingCode: ` ${auto.slice(0, 4)}-${auto.slice(4, 8)}-${auto.slice(8).toLowerCase()} `, access: "auto" }));
  step("the same code once more", await link({ pairingCode: auto, access: "auto" }));

  wire.exchanges.length = 0;
  step("link with full access", await link({ pairingCode: await access({ access: "full-access", purpose: "peer-link" }) }));
  const signIn = wire.exchanges.filter(({ path: route }) => route.startsWith("/oauth") || route.startsWith("/.well"));
  steps.push({
    step: "what went over the wire",
    exchanges: signIn.map(({ method, path: route, headers, body, status, answerHeaders, answer }) =>
      normal({
        method, path: route, contentType: headers["content-type"], body, status,
        answerType: answerHeaders["content-type"], cacheControl: answerHeaders["cache-control"],
        answer: route.startsWith("/.well") ? "<descriptor>" : answer,
      }),
    ),
  });
  step("list", await a.call("peerLinks.list", {}));
  step("names", await a.call("peerLinks.names", {}));
  const clients = await b.client.subscribe("subscribeAuthAccess", {});
  await clients.waitFor((items) => items.length > 0);
  const { items } = await clients.close();
  step(
    "the link among the clients of the right one",
    items[0].payload.clientSessions
      .filter(({ client }) => client.deviceType === "bot")
      .map(({ client, subject, scopes, permissions, method, connected, current }) => ({
        label: client.label, deviceType: client.deviceType, subject, scopes, permissions, method, connected, current,
      })),
  );
  const secrets = path.join(a.sandbox.base, "userdata/secrets");
  step(
    "the token's file",
    readdirSync(secrets)
      .filter((name) => name.startsWith("peer-link-"))
      .map((name) => [name.replace(/[0-9a-f]{32}/, "<hex>"), (statSync(path.join(secrets, name)).mode & 0o777).toString(8)]),
  );

  const paired = step("a code for this client", await a.call("peerLinks.pairClient", right));
  step("which signs it in", (await b.post("/api/auth/browser-session", { credential: paired.credential }, { anonymous: true })).status);
  const forLink = step("a code for a link of another environment", await a.call("peerLinks.pairLink", { ...right, access: "auto" }));
  step("which signs in no browser", (await b.post("/api/auth/browser-session", { credential: forLink.credential }, { anonymous: true })).status);
  step("a code for an environment that is not linked", await a.call("peerLinks.pairClient", { environmentId: "nobody" }));

  // Refused before anything is sent.
  const code = { pairingCode: "ABCDEFGH2345" };
  step("no address", await link({ ...code, url: "right" }));
  step("another protocol", await link({ ...code, url: "ftp://127.0.0.1/" }));
  step("plain http to another machine", await link({ ...code, url: "http://user:word@192.0.2.1:3773/path" }));
  step("this environment", await link({ ...code, url: a.origin }));
  step("an address nobody listens at", await link({ ...code, url: `http://127.0.0.1:${closed}` }));
  stray = createServer((_, response) => response.end("<html></html>"));
  await new Promise((resolve) => stray.listen(0, "127.0.0.1", resolve));
  nameOf(String(stray.address().port), "<stray>");
  step("something else", await link({ ...code, url: `http://127.0.0.1:${stray.address().port}` }));
  step("the picked environment on this machine", await link({ ...code, expectedEnvironmentId: right.environmentId, expectedLabel: "right" }));
  step("a linked environment at another address", await link({ ...code, url: `http://localhost:${b.port}` }));

  await a.down();
  await a.up();
  step("list after a restart", await a.call("peerLinks.list", {}));
  await b.down();
  step("list while the right one is down", await a.call("peerLinks.list", {}));
  step("a code while it is down", await a.call("peerLinks.pairClient", right));
  await b.up();
  step("list when it is back", await a.call("peerLinks.list", {}));
  const again = await a.call("peerLinks.pairClient", right);
  step("a code when it is back", again.type ?? again);

  wire.exchanges.length = 0;
  step("unlink", await a.call("peerLinks.unlink", right));
  steps.push({
    step: "what ends the session there",
    exchanges: wire.exchanges
      .filter(({ path: route }) => route.startsWith("/oauth"))
      .map(({ method, path: route, headers, body, status, answer }) =>
        normal({ method, path: route, contentType: headers["content-type"], body, status, answer }),
      ),
  });
  step("list after unlinking", await a.call("peerLinks.list", {}));
  step("unlink again", await a.call("peerLinks.unlink", right));
  step("files left", readdirSync(secrets).filter((name) => name.startsWith("peer-link-")));

  await link({ pairingCode: await access({ access: "full-access", purpose: "peer-link" }) });
  await b.post("/api/auth/clients/revoke-others", {});
  step("a link the right one ended", await a.call("peerLinks.pairClient", right));
  step("is still listed", await a.call("peerLinks.list", {}));
} finally {
  stray?.close();
  for (const side of sides) await side.down().catch(() => {});
  await wire?.close();
  killEverything();
  rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
}
const text = `${JSON.stringify(steps, null, 1)}\n`;
if (output) writeFileSync(output, text);
else process.stdout.write(text);
process.exit(0);

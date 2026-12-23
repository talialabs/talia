// The requests sent to both servers. Each case starts with an empty database;
// `t` is made in record.mjs. A `note` ends up in the recording, so a failing
// comparison says what the request was for.

import { dpopCases } from "./cases-dpop.mjs";

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;

const EXCHANGE = "urn:ietf:params:oauth:grant-type:token-exchange";
const ACCESS_TOKEN = "urn:ietf:params:oauth:token-type:access_token";
const BOOTSTRAP = "urn:t3:params:oauth:token-type:environment-bootstrap";

const CHROME_ON_MAC =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

/** Pairs a browser with the startup address. */
const pairAdmin = async (t, headers) => {
  const credential = await t.startup();
  const answer = await t.post("/api/auth/browser-session", { credential }, headers);
  return answer.cookie;
};
const sessionId = async (t, headers) => (await t.get("/api/auth/session", headers)).json().sessionId;
const pairingCode = async (t, cookie, body = {}) =>
  (await t.post("/api/auth/pairing-token", body, { cookie })).json();
const exchange = (t, credential, extra = {}, headers, note) =>
  t.form(
    "/oauth/token",
    {
      grant_type: EXCHANGE,
      subject_token: credential,
      subject_token_type: BOOTSTRAP,
      requested_token_type: ACCESS_TOKEN,
      ...extra,
    },
    headers,
    note,
  );
const bearer = (token) => ({ authorization: `Bearer ${token}` });
const tokenOf = (cookie) => cookie.slice(cookie.indexOf("=") + 1);

/** What the web app does, in its order. */
const webAppFlow = async (t) => {
  await t.get("/api/auth/session", {}, "not paired yet");
  const credential = await t.startup();
  const { cookie } = await t.post(
    "/api/auth/browser-session",
    { credential },
    { "user-agent": CHROME_ON_MAC, origin: "http://127.0.0.1:3773" },
  );
  await t.get("/api/auth/session", { cookie });
  const ticket = (await t.http("POST", "/api/auth/websocket-ticket/rpc", { headers: { cookie } })).json();
  await t.get(`/probe/rpc?wsTicket=${ticket.ticket}`, {}, "the socket, with the ticket");
  await t.get("/probe/rpc", { cookie }, "the socket, with the cookie");
  await t.connected((await t.get("/api/auth/session", { cookie })).json().sessionId);
  await t.post("/api/auth/browser-session", { credential }, {}, "the address opened twice");
  t.advance(29 * DAY);
  await t.get("/api/auth/session", { cookie }, "back within the month");
  await t.get("/probe/rpc", { cookie });
  t.advance(DAY - 1);
  await t.get("/api/auth/session", { cookie }, "one millisecond left");
  t.advance(1);
  await t.get("/api/auth/session", { cookie }, "expired");
  await t.get("/probe/rpc", { cookie }, "expired");
  await t.http("POST", "/api/auth/websocket-ticket", { headers: { cookie }, note: "expired" });
};

export const cases = {
  ...dpopCases,
  "web-app": { run: webAppFlow },
  "web-app-remote": { config: { host: "0.0.0.0" }, run: webAppFlow },

  "startup-address": {
    run: async (t) => {
      await t.startup("http://localhost:3773");
      await t.startup("http://192.168.1.20:3773/");
      await t.startup("https://box.example.com/some/path?token=old&keep=1");
      await t.startup("http://[::1]:3773");
    },
  },

  "pairing-codes": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const browser = (credential, note, headers) =>
        t.post("/api/auth/browser-session", { credential }, headers, note);

      const grouped = await pairingCode(t, cookie);
      const spaced = grouped.credential.toLowerCase().match(/.{4}/g).join("-");
      await browser(` ${spaced} `, "typed in groups, in lower case");
      await browser(grouped.credential, "used twice");
      const blanks = await pairingCode(t, cookie);
      await browser(blanks.credential.match(/.{4}/g).join(" \u00a0"), "unusual blanks");

      const labelled = await pairingCode(t, cookie, { label: "  My phone  " });
      await browser(labelled.credential, "the label names the client");

      await browser("ABCDEFGH2345", "never issued");
      await browser("ABCDEFGH2345EXTRA", "not a code");
      await browser("'; DROP TABLE auth_sessions; --", "not a code");

      const late = await pairingCode(t, cookie);
      t.advance(5 * MINUTE - 1);
      const onTime = await pairingCode(t, cookie);
      await browser(late.credential, "one millisecond left");
      t.advance(5 * MINUTE);
      await browser(onTime.credential, "expired");

      const revoked = await pairingCode(t, cookie);
      await t.post("/api/auth/pairing-links/revoke", { id: revoked.id }, { cookie });
      await t.post("/api/auth/pairing-links/revoke", { id: revoked.id }, { cookie }, "again");
      await t.post("/api/auth/pairing-links/revoke", { id: "no-such-link" }, { cookie });
      await browser(revoked.credential, "revoked");
    },
  },

  "browser-session-replaced": {
    run: async (t) => {
      const first = await pairAdmin(t);
      const code = await pairingCode(t, first);
      const { cookie } = await t.post(
        "/api/auth/browser-session",
        { credential: code.credential },
        { cookie: first },
        "a browser that is already paired",
      );
      await t.get("/api/auth/session", { cookie: first }, "the replaced session");
      await t.get("/probe/rpc", { cookie: first }, "the replaced session");
      await t.get("/api/auth/session", { cookie });
      const next = await pairingCode(t, cookie);
      await t.post(
        "/api/auth/browser-session",
        { credential: "WRONGWRONG22" },
        { cookie },
        "a failed exchange replaces nothing",
      );
      await t.get("/api/auth/session", { cookie });
      await t.post(
        "/api/auth/browser-session",
        { credential: next.credential },
        { cookie: `${t.cookieName}=garbage` },
        "a broken cookie is no hindrance",
      );
      const last = await pairingCode(t, cookie);
      await t.post(
        "/api/auth/browser-session",
        { credential: last.credential },
        bearer(tokenOf(cookie)),
        "a bearer header replaces nothing",
      );
      await t.get("/api/auth/session", { cookie });
    },
  },

  "refused-credentials": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const id = await sessionId(t, { cookie });
      const token = tokenOf(cookie);
      const [payload, signature] = token.split(".");
      const claims = JSON.parse(Buffer.from(payload, "base64url").toString("utf8"));
      const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
      // The last character of 32 encoded bytes has two unused bits.
      const last = alphabet.indexOf(signature.at(-1));
      const refused = {
        empty: "",
        "no dot": "garbage",
        "no signature": `${payload}.`,
        "no payload": `.${signature}`,
        "three parts": `${token}.extra`,
        "three parts, the last empty": `${token}.`,
        "another signature": `${payload}.${"A".repeat(43)}`,
        "short signature": `${payload}.${signature.slice(0, 20)}`,
        "signature padded": `${payload}.${signature}=`,
        "signature with other unused bits": `${payload}.${signature.slice(0, -1)}${alphabet[last ^ 1]}`,
        "another key": t.sign(claims, Buffer.alloc(32, 1)),
        "changed claims": `${Buffer.from(JSON.stringify({ ...claims, exp: claims.exp + 1 })).toString("base64url")}.${signature}`,
        "signed, not JSON": t.sign("not json"),
        "signed, a list": t.sign([]),
        "signed, unknown version": t.sign({ ...claims, v: 3 }),
        "signed, no session id": t.sign({ ...claims, sid: undefined }),
        "signed, blank session id": t.sign({ ...claims, sid: "  " }),
        "signed, unknown scope": t.sign({ ...claims, scopes: ["root"] }),
        "signed, unknown method": t.sign({ ...claims, method: "password" }),
        "signed, expiry as text": t.sign({ ...claims, exp: String(claims.exp) }),
        "signed, expiry out of range": t.sign({ ...claims, exp: 9e15 }),
        "signed, expired": t.sign({ ...claims, exp: t.now() }),
        "signed, peer link flag not 1": t.sign({ ...claims, plk: 2 }),
        "signed, unknown runtime mode": t.sign({ ...claims, rtc: "wild" }),
        "signed, unknown session": t.sign({ ...claims, sid: "7a11a000-0000-4000-8000-0000000000ff" }),
        "signed, a socket ticket": t.sign({ v: 1, kind: "websocket", sid: id, iat: claims.iat, exp: claims.exp }),
        "signed, bound to a key": t.sign({ ...claims, jkt: "thumbprint" }),
      };
      const accepted = {
        "as issued": token,
        "signed, version 2": t.sign({ ...claims, v: 2 }),
        "signed, unknown claim": t.sign({ ...claims, more: true }),
        "signed, other key order": t.sign(Object.fromEntries(Object.entries(claims).reverse())),
        "signed, fewer scopes than the row": t.sign({ ...claims, scopes: [] }),
        "signed, method of the token wins": t.sign({ ...claims, method: "bearer-access-token" }),
        "signed, expired peer link": t.sign({ ...claims, plk: 1, exp: t.now() }),
      };
      for (const [note, value] of Object.entries({ ...refused, ...accepted })) {
        await t.get("/probe/rpc", bearer(value), `bearer: ${note}`);
        await t.get("/api/auth/session", { cookie: `${t.cookieName}=${value}` }, `cookie: ${note}`);
      }
      await t.http("POST", "/api/auth/websocket-ticket", { note: "nothing sent" });
      await t.http("POST", "/api/auth/websocket-ticket", { headers: { authorization: "Basic abc" } });
      await t.http("POST", "/api/auth/websocket-ticket", { headers: { authorization: "Bearer" } });
      await t.http("POST", "/api/auth/websocket-ticket", { headers: { authorization: "Bearer   " } });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { authorization: `bEaReR   ${token}  ` },
        note: "any case, blanks around",
      });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { authorization: `DPoP ${token}` },
        note: "a DPoP header on a session without a key",
      });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { authorization: `DPoP ${token}`, cookie },
        note: "the cookie is taken, but the DPoP header still refuses it",
      });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { authorization: "Bearer garbage", cookie },
        note: "the cookie comes first",
      });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { authorization: `Bearer ${token}`, cookie: `${t.cookieName}=garbage` },
        note: "a broken cookie is not skipped",
      });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { cookie: `t3_session=${token}` },
        note: "the old cookie name counts only on a remote-reachable server",
      });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { cookie: `other=1; ${t.cookieName}="${token}"; ${t.cookieName}=second` },
        note: "quoted, and sent twice",
      });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { cookie: `${t.cookieName}=${token.replace(".", "%2E")}` },
        note: "percent-encoded",
      });
    },
  },

  origins: {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const token = tokenOf(cookie);
      const tries = {
        "same host": { origin: "http://127.0.0.1:3773" },
        "another port": { origin: "http://127.0.0.1:4000" },
        "another site": { origin: "https://evil.example" },
        "another site, sec-fetch-site same-origin": { origin: "https://evil.example", "sec-fetch-site": "same-origin" },
        "same host, sec-fetch-site same-site": { origin: "http://127.0.0.1:3773", "sec-fetch-site": "same-site" },
        "no origin, sec-fetch-site cross-site": { "sec-fetch-site": "cross-site" },
        null: { origin: "null" },
        "not a URL": { origin: "nonsense" },
        "no host in it": { origin: "file:///etc/passwd" },
        "the desktop app": { origin: "t3code://app" },
        "the desktop app in development": { origin: "t3code-dev://app" },
        "like the desktop app": { origin: "t3code://application" },
        "https, same host": { origin: "https://127.0.0.1:3773" },
        "default port left out": { origin: "http://box.example", host: "box.example" },
        "default port written": { origin: "http://box.example:80", host: "box.example" },
        "default port in the host": { origin: "http://box.example", host: "box.example:80" },
        "upper case": { origin: "HTTP://Box.Example", host: "BOX.example" },
        "forwarded host": { origin: "https://box.example", "x-forwarded-host": " Box.Example , inner:3773" },
        "forwarded host, second": { origin: "https://box.example", "x-forwarded-host": "inner:3773, box.example" },
        "forwarded header is not read": { origin: "https://box.example", forwarded: "host=box.example" },
        "blank forwarded host": { origin: "http://", "x-forwarded-host": "" },
        "with a path": { origin: "http://127.0.0.1:3773/path" },
        "with a user": { origin: "http://user@127.0.0.1:3773" },
      };
      for (const [note, headers] of Object.entries(tries)) {
        await t.get("/probe/rpc", { ...headers, cookie }, `socket: ${note}`);
      }
      await t.http("POST", "/api/auth/websocket-ticket", { headers: { cookie, origin: "https://evil.example" } });
      await t.get("/api/auth/session", { cookie, origin: "https://evil.example" });
      await t.http("POST", "/api/auth/websocket-ticket", {
        headers: { ...bearer(token), origin: "https://evil.example" },
        note: "a bearer token is not sent by a browser on its own",
      });
      const code = await pairingCode(t, cookie);
      await t.post(
        "/api/auth/browser-session",
        { credential: code.credential },
        { origin: "https://evil.example" },
        "holding the code is enough here",
      );
    },
  },

  "remote-reachable": {
    config: { host: "0.0.0.0" },
    run: async (t) => {
      const https = { "x-forwarded-proto": "https" };
      const cookie = await pairAdmin(t, https);
      const token = tokenOf(cookie);
      await t.get("/api/auth/session", { cookie: `t3_session=${token}` }, "the old name is moved");
      await t.get("/api/auth/session", { cookie: `t3_session=${token}`, ...https });
      await t.get("/api/auth/session", { cookie: "t3_session=garbage" });
      await t.get("/api/auth/session", { cookie: "t3_session=" }, "empty is nothing");
      await t.get("/probe/rpc", { cookie: "t3_session=" });
      await t.get("/api/auth/session", { cookie: `t3_session=${token}`, origin: "https://evil.example" });
      await t.get("/probe/rpc", { cookie: `t3_session=${token}`, origin: "https://evil.example" });
      await t.get("/api/auth/session", { cookie: `t3_session=${token}`, authorization: "Bearer garbage" });
      const code = await pairingCode(t, cookie);
      await t.post(
        "/api/auth/browser-session",
        { credential: code.credential },
        { cookie: `t3_session=${token}` },
        "the old name is replaced too",
      );
      await t.get("/api/auth/session", { cookie });
      for (const [note, value] of [
        ["upper case is not https", "HTTPS"],
        ["a list is not https", "https, http"],
      ]) {
        const credential = await t.startup();
        await t.post("/api/auth/browser-session", { credential }, { "x-forwarded-proto": value }, note);
      }
    },
  },

  "bearer-tokens": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const use = async (body, extra, headers, note) => {
        const { credential } = await pairingCode(t, cookie, body);
        return exchange(t, credential, extra, headers, note);
      };
      const plain = (await use({}, {}, {}, "all the code grants")).json();
      await t.get("/api/auth/session", bearer(plain.access_token));
      await t.get("/probe/rpc", bearer(plain.access_token));
      await t.http("POST", "/api/auth/websocket-ticket/media", { headers: bearer(plain.access_token) });

      const named = (
        await use(
          { label: "Laptop" },
          { scope: "orchestration:read terminal:read", client_label: "ignored", client_device_type: "tablet", client_os: "Plan 9" },
          { "user-agent": CHROME_ON_MAC },
          "fewer scopes; the code's label wins",
        )
      ).json();
      await t.get("/api/auth/session", bearer(named.access_token));
      await use({}, { client_label: " My CLI " }, { "user-agent": "curl/8.5.0" });
      await use({}, { scope: "orchestration:read orchestration:read future:scope review:write" }, {}, "repeats and unknown names");
      await use({}, { scope: "relay:configure orchestration:read" }, {}, "what the code lacks is left out");

      const { credential } = await pairingCode(t, cookie, { scopes: ["orchestration:read"] });
      await exchange(t, credential, { scope: "terminal:operate" }, {}, "nothing granted, and not spent");
      await exchange(t, credential, { scope: "review:write" }, {}, "a retired scope");
      await exchange(t, credential, { scope: "future:scope" }, {}, "an unknown scope");
      await exchange(t, credential, { scope: 'orch"estration' }, {}, "not a scope");
      await exchange(t, credential, { scope: "a  b" }, {}, "two blanks");
      await exchange(t, credential, { scope: " orchestration:read " }, {}, "trimmed");
      await exchange(t, credential, {}, {}, "spent");
      await exchange(t, "nonsense", {}, {}, "never issued");

      await t.http("POST", "/oauth/token", { note: "no body" });
      await t.form("/oauth/token", {}, {}, "empty form");
      await exchange(t, "x", { grant_type: "password" });
      await exchange(t, "x", { requested_token_type: BOOTSTRAP });
      await exchange(t, "x", { client_device_type: "toaster" });
      await exchange(t, "   ");
      await t.post("/oauth/token", { grant_type: EXCHANGE }, {}, "JSON instead of a form");
      await exchange(t, plain.access_token, { subject_token_type: ACCESS_TOKEN }, {}, "a renewal without a proof");
      await exchange(t, plain.access_token, { subject_token_type: ACCESS_TOKEN, scope: "orchestration:read" });
      const kept = await pairingCode(t, cookie);
      await exchange(t, kept.credential, {}, { dpop: "not-a-proof" }, "a broken proof");
      await exchange(t, kept.credential, {}, { dpop: "" }, "an empty proof");
      await exchange(t, kept.credential, {}, { authorization: "DPoP x" }, "only the dpop header counts here");
      t.advance(30 * DAY);
      await t.get("/probe/rpc", bearer(plain.access_token), "expired");
    },
  },

  tickets: {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const id = await sessionId(t, { cookie });
      const mint = async (path = "") =>
        (await t.http("POST", `/api/auth/websocket-ticket${path}`, { headers: { cookie } })).json().ticket;
      const rpc = (ticket, headers, note) =>
        t.get(`/probe/rpc?wsTicket=${encodeURIComponent(ticket)}`, headers, note);
      const media = (ticket, headers, note) =>
        t.get(`/probe/media?wsTicket=${encodeURIComponent(ticket)}`, headers, note);

      await t.http("POST", "/api/auth/websocket-ticket/other", { headers: { cookie }, note: "no such use" });
      await rpc(await mint());
      await media(await mint(), {}, "the bare path makes tickets for both");
      await rpc(await mint("/media"), {}, "wrong route");
      await media(await mint("/rpc"), {}, "wrong route");
      const shared = await mint("/media");
      await media(shared);
      await media(shared, {}, "media tickets are shared by several requests");

      await rpc(await mint("/rpc"), { origin: "https://evil.example" }, "a ticket has no origin check");
      await rpc("garbage", { cookie }, "a broken ticket does not fall back to the cookie");
      await rpc("   ", { cookie }, "a blank ticket does");
      await t.get("/probe/rpc?wsTicket=", { cookie });
      await t.get("/probe/rpc?wsTicket=", {});
      const twice = await mint("/rpc");
      await t.get(`/probe/rpc?wsTicket=garbage&wsTicket=${twice}`, {}, "the last one counts");
      await t.get(`/probe/rpc?wsTicket=${await mint("/rpc")}&wsTicket=garbage`, {}, "the last one counts");
      await rpc(tokenOf(cookie), {}, "a session token is not a ticket");
      const unused = await mint("/rpc");
      await t.get("/probe/rpc", { cookie: `${t.cookieName}=${unused}` }, "a ticket is not a session");
      await t.get("/probe/rpc", bearer(unused), "a ticket is not a session");
      await t.get("/api/auth/session?wsTicket=x", { cookie }, "only sockets and media read it");

      const at = t.now();
      const claims = { v: 1, kind: "websocket", sid: id, aud: "rpc", iat: at, exp: at + 1000 };
      const refused = {
        "another key": t.sign(claims, Buffer.alloc(32, 1)),
        "three parts": `${t.sign(claims)}.x`,
        "version 2": t.sign({ ...claims, v: 2 }),
        "unknown use": t.sign({ ...claims, aud: "shell" }),
        "not JSON": t.sign("{"),
        "expiry out of range": t.sign({ ...claims, exp: 9e15 }),
        "unknown session": t.sign({ ...claims, sid: "nobody" }),
        "development session": t.sign({ ...claims, sid: "dev-auth-x" }),
        "bound to a key": t.sign({ ...claims, jkt: "thumbprint" }),
      };
      for (const [note, ticket] of Object.entries(refused)) await rpc(ticket, {}, note);
      await rpc(t.sign(claims), {}, "as upstream makes them");

      const late = await mint("/rpc");
      const later = await mint("/rpc");
      t.advance(5 * MINUTE - 1);
      await rpc(late, {}, "one millisecond left");
      t.advance(1);
      await rpc(later, {}, "expired");
      t.advance(30 * DAY - 5 * MINUTE - 10);
      const outlives = await mint("/rpc");
      t.advance(10);
      await rpc(outlives, {}, "the session expired before the ticket");
    },
  },

  "tickets-of-ended-sessions": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const code = await pairingCode(t, cookie);
      const other = (await t.post("/api/auth/browser-session", { credential: code.credential })).cookie;
      const id = await sessionId(t, { cookie: other });
      const { ticket } = (await t.http("POST", "/api/auth/websocket-ticket/rpc", { headers: { cookie: other } })).json();
      await t.post("/api/auth/clients/revoke", { sessionId: id }, { cookie });
      await t.get(`/probe/rpc?wsTicket=${ticket}`, {}, "revoked");
      await t.get("/probe/rpc", { cookie: other }, "revoked");
      await t.http("POST", "/api/auth/websocket-ticket/rpc", { headers: { cookie: other }, note: "revoked" });
      await t.get("/api/auth/session", { cookie: other }, "revoked");
    },
  },

  "pairing-token-requests": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const ask = (body, note, headers = { cookie }) =>
        t.post("/api/auth/pairing-token", body, headers, note);
      await ask({ scopes: [] }, "no scopes");
      await ask({ scopes: ["orchestration:read", "orchestration:read"] }, "a repeated scope");
      await ask({ scopes: ["review:write"] }, "a retired scope");
      await ask({ scopes: ["root"] }, "an unknown scope");
      await ask({ scopes: "orchestration:read" });
      await ask({ label: "   " });
      await ask({ label: 5 });
      await ask({ label: null });
      await ask({ unknown: true }, "extra keys are ignored");
      await ask([]);
      await ask(null);
      await ask({ bindToSessionKey: true }, "this session has no key");
      await ask({ bindToSessionKey: false });
      await ask({ purpose: "other" });
      await ask({ purpose: "peer-link" }, "needs an access level");
      await ask({}, "nobody", {});
      await t.http("POST", "/api/auth/pairing-token", { headers: { cookie }, note: "no body" });
      await t.http("POST", "/api/auth/pairing-token", {
        headers: { cookie, "content-type": "application/json" },
        raw: "{broken",
      });
      await t.http("POST", "/api/auth/pairing-token", {
        headers: { cookie, "content-type": "text/plain" },
        raw: "{}",
      });

      const few = await ask({ scopes: ["orchestration:read", "access:write"], label: "Few" });
      const limited = (await t.post("/api/auth/browser-session", { credential: few.json().credential })).cookie;
      await ask({}, "scopes the caller does not have", { cookie: limited });
      await ask({ scopes: ["orchestration:read", "filesystem:read"] }, "one of them", { cookie: limited });
      await ask({ scopes: ["access:write"] }, "what it has", { cookie: limited });
    },
  },

  "malformed-requests": {
    run: async (t) => {
      const raw = (path, body, type, note) =>
        t.http("POST", path, { raw: body, headers: type ? { "content-type": type } : {}, note });
      const path = "/api/auth/browser-session";
      await t.http("POST", path, { note: "no body" });
      await raw(path, "{broken", "application/json");
      await raw(path, "", "application/json", "empty JSON");
      await raw(path, "{}", "application/json");
      await raw(path, "[]", "application/json");
      await raw(path, "null", "application/json");
      await raw(path, '{"credential":"   "}', "application/json");
      await raw(path, '{"credential":5}', "application/json");
      await raw(path, '{"credential":"X"}', "text/plain", "wrong type");
      await raw(path, '{"credential":"X"}', "application/json; charset=utf-8");
      await raw(path, '{"credential":"X"}', "APPLICATION/JSON");
      await raw(path, '{"credential":"X"}', undefined, "no type");
      await raw(path, "credential=X", "application/x-www-form-urlencoded");
      await raw(path, '{"credential":"X","credential":"  Y  "}', "application/json");

      const cookie = await pairAdmin(t);
      const send = (target, body) => t.post(target, body, { cookie });
      await send("/api/auth/pairing-links/revoke", {});
      await send("/api/auth/pairing-links/revoke", { id: "" });
      await send("/api/auth/clients/revoke", {});
      await send("/api/auth/clients/revoke", { sessionId: "  " });
      await send("/api/auth/clients/revoke", { sessionId: 1 });
      await send("/api/auth/connect-devices/revoke", {});
      await send("/api/auth/clients/revoke-others", { anything: 1 });
      // Who asks is checked before what they send.
      await t.post("/api/auth/clients/revoke", {}, {}, "malformed, and from nobody");
    },
  },

  "missing-scope": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const { credential } = await pairingCode(t, cookie, {
        scopes: ["orchestration:read", "access:read"],
      });
      const limited = { cookie: (await t.post("/api/auth/browser-session", { credential })).cookie };
      await t.get("/api/auth/session", limited);
      await t.post("/api/auth/pairing-token", {}, limited);
      await t.post("/api/auth/pairing-links/revoke", { id: "x" }, limited);
      await t.post("/api/auth/clients/revoke", { sessionId: "x" }, limited);
      await t.http("POST", "/api/auth/clients/revoke-others", { headers: limited });
      await t.post("/api/auth/connect-devices/revoke", { proofKeyThumbprint: "x" }, limited);
      await t.post("/api/auth/clients/revoke", {}, limited, "malformed, and without the scope");
      await t.http("POST", "/api/auth/websocket-ticket", { headers: limited, note: "needs no scope" });
    },
  },

  "revoke-clients": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const own = await sessionId(t, { cookie });
      const join = async () => {
        const { credential } = await pairingCode(t, cookie);
        return (await t.post("/api/auth/browser-session", { credential })).cookie;
      };
      const phone = await join();
      const tablet = await join();
      await t.post("/api/auth/clients/revoke", { sessionId: own }, { cookie }, "one's own session");
      const phoneId = await sessionId(t, { cookie: phone });
      await t.connected(phoneId);
      await t.post("/api/auth/clients/revoke", { sessionId: phoneId }, { cookie });
      await t.post("/api/auth/clients/revoke", { sessionId: phoneId }, { cookie }, "again");
      await t.post("/api/auth/clients/revoke", { sessionId: "nobody" }, { cookie });
      await t.get("/api/auth/session", { cookie: phone });
      const open = await pairingCode(t, cookie);
      t.advance(1000);
      await t.http("POST", "/api/auth/clients/revoke-others", { headers: { cookie } });
      await t.http("POST", "/api/auth/clients/revoke-others", { headers: { cookie }, note: "nobody left" });
      await t.get("/probe/rpc", { cookie: tablet });
      await t.get("/probe/rpc", { cookie });
      await t.post(
        "/api/auth/browser-session",
        { credential: open.credential },
        {},
        "unspent codes go with the others",
      );
    },
  },

  "mcp-clients": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const tokens = await t.rows("MCP clients, linked and not", async (up) => {
        const client = (label, access, peerLink = false) =>
          up.auth((service) =>
            service.issueMcpClientSession({ label, access, peerLink, client: { deviceType: "bot" } }),
          );
        const issue = (input) => up.sessions((service) => service.issue(input));
        return {
          cli: await client("t3 thread cli", "full-access"),
          asks: await client("Asks first", "approval-required"),
          edits: await client("Edits", "auto-accept-edits"),
          auto: await client("Auto", "auto"),
          reader: await client("Reader", "read-only"),
          link: await client("T3 Code · other", "auto", true),
          unnamed: await issue({
            method: "bearer-access-token",
            subject: "mcp-client",
            scopes: ["orchestration:read", "orchestration:operate"],
          }),
          bound: await issue({
            method: "dpop-access-token",
            subject: "mcp-client",
            proofKeyThumbprint: "phone-key",
            scopes: ["orchestration:read"],
          }),
          user: await up.auth((service) => service.issueSession({ label: "CLI" })),
        };
      });
      const asks = (name, note) => t.get("/probe/mcp", bearer(tokens[name].token), note ?? name);
      for (const name of Object.keys(tokens)) await asks(name);
      await t.get("/probe/mcp", {}, "no token");
      await t.get("/probe/mcp", { cookie: `${t.cookieName}=${tokens.cli.token}` }, "a cookie does not count");
      await t.get("/probe/rpc", bearer(tokens.cli.token), "only for /mcp");
      await t.get("/api/auth/session", bearer(tokens.cli.token));
      t.advance(2 * DAY);
      await asks("cli", "used again, it ends when it was made to");
      await asks("link", "a link is kept longer");
      await t.post("/api/auth/clients/revoke", { sessionId: tokens.cli.sessionId }, { cookie });
      await asks("cli", "revoked");
      t.advance(18 * DAY);
      await asks("link", "kept again");
      await asks("asks", "not yet expired");
      t.advance(15 * DAY);
      await asks("asks", "expired");
      await asks("link", "kept by its use");
    },
  },

  "rows-of-upstream": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const own = await sessionId(t, { cookie });
      const tokens = await t.rows("sessions talia-auth cannot make itself", async (up) => {
        const issue = (input) => up.sessions((service) => service.issue(input));
        const bound = await issue({
          method: "dpop-access-token",
          subject: "one-time-token",
          proofKeyThumbprint: "phone-key",
          scopes: ["orchestration:read"],
        });
        const renewed = await issue({
          method: "dpop-access-token",
          subject: "one-time-token",
          proofKeyThumbprint: "phone-key",
          renewalWindow: up.Duration.days(90),
        });
        const agent = await issue({
          method: "bearer-access-token",
          subject: "mcp-client",
          scopes: ["orchestration:read"],
        });
        const cli = await up.auth((service) => service.issueSession({ label: "CLI" }));
        const agentTicket = await up.sessions((service) => service.issueWebSocketToken(agent.sessionId));
        const boundTicket = await up.sessions((service) =>
          service.issueWebSocketToken(bound.sessionId, { audience: "rpc", proofKeyThumbprint: "phone-key" }),
        );
        const boundMedia = await up.sessions((service) =>
          service.issueWebSocketToken(bound.sessionId, { audience: "media" }),
        );
        await up.links((service) => service.trustConnectDevice("phone-key", { deviceType: "mobile", label: "Phone" }));
        await up.links((service) => service.trustConnectDevice("other-key", { deviceType: "desktop" }));
        const waiting = await up.links((service) =>
          service.issueOneTimeToken({
            subject: "cloud-connect",
            label: "T3 Connect",
            proofKeyThumbprint: "waiting-key",
            requiresConnectApproval: true,
          }),
        );
        const keyed = await up.links((service) =>
          service.issueOneTimeToken({ proofKeyThumbprint: "phone-key" }),
        );
        const approval = await up.links((service) =>
          service.issueOneTimeToken({ mcpApproval: "auto", scopes: ["orchestration:read"] }),
        );
        return { bound, renewed, agent, cli, agentTicket, boundTicket, boundMedia, waiting, keyed, approval };
      });
      await t.get("/api/auth/session", bearer(tokens.cli.token), "a session of the command line");
      await t.get("/probe/rpc", bearer(tokens.agent.token), "an agent's session is only for agents");
      await t.get("/api/auth/session", bearer(tokens.agent.token));
      await t.get(`/probe/rpc?wsTicket=${tokens.agentTicket.token}`, {}, "nor is its ticket");
      await t.get("/probe/rpc", bearer(tokens.bound.token), "bound to a key, sent as a bearer token");
      await t.get("/probe/rpc", { authorization: `DPoP ${tokens.bound.token}` }, "without a proof");
      await t.get("/probe/rpc", { cookie: `${t.cookieName}=${tokens.bound.token}` });
      await t.get(`/probe/rpc?wsTicket=${tokens.boundTicket.token}`, {}, "a bound ticket without a proof");
      await t.get(`/probe/rpc?wsTicket=${tokens.boundTicket.token}&dpop=nonsense`, {});
      await t.get(`/probe/media?wsTicket=${tokens.boundMedia.token}`, {}, "media tickets are not bound");
      const browser = (credential, note) =>
        t.post("/api/auth/browser-session", { credential }, {}, note);
      await browser(tokens.waiting.credential, "waits for approval");
      await exchange(t, tokens.waiting.credential, {}, {}, "waits for approval");
      await browser(tokens.keyed.credential, "bound to a key");
      await browser(tokens.approval.credential, "for an agent's sign-in");
      await browser(tokens.approval.credential.toLowerCase(), "for an agent's sign-in");

      const watcher = await t.subscribe(own);
      await t.post("/api/auth/pairing-links/revoke", { id: tokens.waiting.id }, { cookie });
      await watcher.drain();
      await t.post("/api/auth/clients/revoke", { sessionId: tokens.bound.sessionId }, { cookie }, "takes the device along");
      await watcher.drain();
      await browser(tokens.keyed.credential, "gone with the device");
      await t.post("/api/auth/connect-devices/revoke", { proofKeyThumbprint: "phone-key" }, { cookie });
      await t.post("/api/auth/connect-devices/revoke", { proofKeyThumbprint: "other-key" }, { cookie });
      await watcher.drain();
      await t.http("POST", "/api/auth/clients/revoke-others", { headers: { cookie } });
      await watcher.close();
    },
  },

  "access-stream": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const own = await sessionId(t, { cookie });
      await pairingCode(t, cookie, { label: "Older" });
      t.advance(1000);
      const gone = await pairingCode(t, cookie, { scopes: ["orchestration:read", "terminal:read"] });
      const limitedCode = await pairingCode(t, cookie, { scopes: ["orchestration:read"] });
      await t.startup();
      const limited = (
        await t.post("/api/auth/browser-session", { credential: limitedCode.credential }, { "user-agent": CHROME_ON_MAC })
      ).cookie;
      const limitedId = await sessionId(t, { cookie: limited });
      t.advance(1000);
      const spare = await pairingCode(t, cookie);
      await exchange(t, spare.credential, { scope: "orchestration:read access:write" });
      const watcher = await t.subscribe(own);
      await t.connected(own);
      await watcher.drain();
      await t.connected(own);
      await watcher.drain();
      await t.disconnected(own);
      await watcher.drain();
      t.advance(1000);
      await t.connected(limitedId);
      const code = await pairingCode(t, cookie, { label: "Newer" });
      await t.post("/api/auth/pairing-links/revoke", { id: gone.id }, { cookie });
      await watcher.drain();
      const phone = (await t.post("/api/auth/browser-session", { credential: code.credential })).cookie;
      await watcher.drain();
      const next = await pairingCode(t, phone);
      await t.post("/api/auth/browser-session", { credential: next.credential }, { cookie: phone });
      await watcher.drain();
      const ordered = await t.subscribe(limitedId);
      await ordered.close();
      t.advance(30 * DAY);
      const expired = await t.subscribe(limitedId);
      await expired.close();
      await watcher.drain();
      await t.disconnected(limitedId);
      await t.disconnected(own);
      await watcher.drain();
      const empty = await t.subscribe(own);
      await empty.close();
      await watcher.close();
    },
  },

  "client-metadata": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const tries = [
        {},
        { "user-agent": "   " },
        { "user-agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) CriOS/143.0 Mobile Safari/604.1" },
        { "x-forwarded-for": "203.0.113.9, 100.101.102.103" },
        { "x-forwarded-for": "100.101.102.103, nonsense" },
        { "x-forwarded-for": "::ffff:192.168.7.7" },
        { "x-forwarded-for": "fe80::1%eth0" },
        { "x-forwarded-for": "" },
        { "x-real-ip": "203.0.113.9", forwarded: "for=203.0.113.9" },
      ];
      for (const headers of tries) {
        const { credential } = await pairingCode(t, cookie);
        await t.post("/api/auth/browser-session", { credential }, headers);
      }
      const watcher = await t.subscribe("nobody");
      await watcher.close();
    },
  },
};

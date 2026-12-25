// Tokens bound to a key of the device (DPoP): the requests of a paired phone or
// browser, and of someone who holds a copy of its token. The keys are made
// from their names and the signatures are deterministic, so a new recording
// gives the same file.

import * as NodeCryptoBuiltin from "node:crypto";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const requireFromShared = createRequire(`${process.env.TALIA_UPSTREAM}/packages/shared/package.json`);
const { p256 } = await import(pathToFileURL(requireFromShared.resolve("@noble/curves/nist")).href);

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

const EXCHANGE = "urn:ietf:params:oauth:grant-type:token-exchange";
const ACCESS_TOKEN = "urn:ietf:params:oauth:token-type:access_token";
const BOOTSTRAP = "urn:t3:params:oauth:token-type:environment-bootstrap";
const ORIGIN = "http://127.0.0.1:3773";

const base64url = (value) => Buffer.from(value).toString("base64url");
const sha256 = (value) => NodeCryptoBuiltin.createHash("sha256").update(value).digest();
const hashOf = (value) => base64url(sha256(value));

/** A device's key and the proofs it signs. */
const makeKey = (name) => {
  const secret = sha256(`talia dpop ${name}`);
  const point = p256.getPublicKey(secret, false);
  const jwk = { kty: "EC", crv: "P-256", x: base64url(point.slice(1, 33)), y: base64url(point.slice(33)) };
  let made = 0;
  /** A signature over whatever `head.body` says. */
  const sign = (head, body, { high = false } = {}) => {
    let signature = p256.sign(sha256(`${head}.${body}`), secret, { prehash: false });
    if (signature.hasHighS() !== high) {
      signature = new p256.Signature(signature.r, p256.CURVE.n - signature.s);
    }
    return base64url(signature.toCompactRawBytes());
  };
  const key = {
    jwk,
    thumbprint: hashOf(JSON.stringify({ crv: jwk.crv, kty: jwk.kty, x: jwk.x, y: jwk.y })),
    sign,
    nextId: () => `${name}-${made++}`,
    /** A compact proof; `claims` and `header` may be any text or value. */
    compact: (claims, { header = {}, high, pad = false } = {}) => {
      const text = (value) => (typeof value === "string" ? value : JSON.stringify(value));
      const whole = typeof header === "string" ? header : { typ: "dpop+jwt", alg: "ES256", jwk, ...header };
      let head = base64url(text(whole));
      if (pad) head += "=".repeat((4 - (head.length % 4)) % 4);
      const body = base64url(text(claims));
      return `${head}.${body}.${sign(head, body, { high })}`;
    },
  };
  return key;
};

/** What a client's proof claims about a request. */
const claims = (t, key, method, path, extra = {}) => ({
  htm: method,
  htu: `${ORIGIN}${path}`,
  jti: key.nextId(),
  iat: Math.floor(t.now() / 1000),
  ...extra,
});
const prove = (t, key, method, path, extra) => key.compact(claims(t, key, method, path, extra));

/** Headers of a request made with a bound token. */
const dpop = (t, key, token, method, path, extra) => ({
  authorization: `DPoP ${token}`,
  dpop: prove(t, key, method, path, { ath: hashOf(token), ...extra }),
});
const me = (t, key, token, note) =>
  t.get("/api/auth/session", dpop(t, key, token, "GET", "/api/auth/session"), note);
const ticketFor = (t, headers, note, use = "rpc") =>
  t.http("POST", `/api/auth/websocket-ticket${use && `/${use}`}`, { headers, note });
const boundTicket = (t, key, token, note, use = "rpc") =>
  ticketFor(t, dpop(t, key, token, "POST", `/api/auth/websocket-ticket${use && `/${use}`}`), note, use);

const exchange = (t, credential, headers, note, extra = {}) =>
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
const tokenProof = (t, key, extra) => ({ dpop: prove(t, key, "POST", "/oauth/token", extra) });
const renew = (t, token, headers, note, extra = {}) =>
  exchange(t, token, headers, note, { subject_token_type: ACCESS_TOKEN, ...extra });

const pairAdmin = async (t) => {
  const credential = await t.startup();
  return (await t.post("/api/auth/browser-session", { credential })).cookie;
};
const code = async (t, cookie, body = {}) =>
  (await t.post("/api/auth/pairing-token", body, { cookie })).json().credential;
/** A device paired by a link, whose session renews. */
const paired = async (t, cookie, key, note) =>
  (await exchange(t, await code(t, cookie), tokenProof(t, key), note)).json().access_token;

export const dpopCases = {
  /** A pairing code with a proof makes a bound token; a bad proof spends no code. */
  "dpop-exchange": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const phone = makeKey("phone");
      const other = makeKey("other");

      const startup = await t.startup();
      const first = (await exchange(t, startup, tokenProof(t, phone), "the startup code: bound, never renewed")).json();
      await me(t, phone, first.access_token, "who the bound token is");
      const limited = await code(t, cookie, { scopes: ["orchestration:read"], label: "Phone" });
      const second = (
        await exchange(t, limited, tokenProof(t, phone), "a pairing link: bound and renewable", {
          client_device_type: "mobile",
          client_os: "iOS",
        })
      ).json();
      await me(t, phone, second.access_token);
      await t.get("/api/auth/session", { cookie }, "the list of clients is not a proof's business");

      const kept = await code(t, cookie);
      const good = () => claims(t, phone, "POST", "/oauth/token");
      const without = (name) => {
        const all = good();
        delete all[name];
        return all;
      };
      const tamper = (proof, part, change) => {
        const parts = proof.split(".");
        parts[part] = change(parts[part]);
        return parts.join(".");
      };
      const bad = {
        "no dots": "proof",
        "two parts": "a.b",
        "four parts": `${phone.compact(good())}.x`,
        "an empty part": "a..c",
        "a header that is not JSON": phone.compact(good(), { header: "nonsense" }),
        "another type": phone.compact(good(), { header: { typ: "jwt" } }),
        "another algorithm": phone.compact(good(), { header: { alg: "HS256" } }),
        "no key": phone.compact(good(), { header: { jwk: undefined } }),
        "a private key in the header": phone.compact(good(), { header: { jwk: { ...phone.jwk, d: "AA" } } }),
        "another curve": phone.compact(good(), { header: { jwk: { ...phone.jwk, crv: "P-384" } } }),
        "a key without x": phone.compact(good(), { header: { jwk: { kty: "EC", crv: "P-256", y: phone.jwk.y } } }),
        "a key with a short x": phone.compact(good(), { header: { jwk: { ...phone.jwk, x: "AAAA" } } }),
        "a point off the curve": phone.compact(good(), { header: { jwk: { ...phone.jwk, y: phone.jwk.x } } }),
        "a key spelt with padding": phone.compact(good(), { header: { jwk: { ...phone.jwk, x: `${phone.jwk.x}=` } } }),
        "a payload that is not JSON": phone.compact("nonsense"),
        "a payload that is a list": phone.compact([]),
        "no method": phone.compact(without("htm")),
        "no address": phone.compact(without("htu")),
        "no id": phone.compact(without("jti")),
        "an empty id": phone.compact({ ...good(), jti: "" }),
        "no time": phone.compact(without("iat")),
        "a time in a string": phone.compact({ ...good(), iat: String(good().iat) }),
        "a time with a fraction": phone.compact({ ...good(), iat: good().iat + 0.5 }),
        "a token hash that is no string": phone.compact({ ...good(), ath: 1 }),
        "another method": phone.compact({ ...good(), htm: "GET" }),
        "another path": prove(t, phone, "POST", "/oauth/other"),
        "another host": phone.compact({ ...good(), htu: "http://localhost:3773/oauth/token" }),
        "another scheme": phone.compact({ ...good(), htu: "https://127.0.0.1:3773/oauth/token" }),
        "a query in the address": prove(t, phone, "POST", "/oauth/token?x=1"),
        "too old": phone.compact({ ...good(), iat: good().iat - 301 }),
        "from the future": phone.compact({ ...good(), iat: good().iat + 302 }),
        "signed by another key": tamper(phone.compact(good()), 2, () => other.sign("a", "b")),
        "a signature with padding": `${phone.compact(good())}==`,
        "a signature cut short": phone.compact(good()).slice(0, -2),
        "a signature spelt twice": tamper(phone.compact(good()), 2, (text) => {
          const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
          return text.slice(0, -1) + alphabet[alphabet.indexOf(text.at(-1)) + 1];
        }),
        "a claim changed after signing": tamper(phone.compact(good()), 1, () => base64url(JSON.stringify(good()))),
      };
      for (const [note, proof] of Object.entries(bad)) {
        await exchange(t, kept, { dpop: proof }, note);
      }
      await exchange(t, kept, tokenProof(t, phone), "none of them spent the code");

      const fine = async (note, proof, headers = {}) =>
        exchange(t, await code(t, cookie), { dpop: proof, ...headers }, note);
      await fine("five minutes old", phone.compact({ ...good(), iat: good().iat - 300 }));
      await fine("five minutes ahead", phone.compact({ ...good(), iat: good().iat + 300 }));
      await fine("a method in small letters", phone.compact({ ...good(), htm: "post" }));
      await fine("a signature with a high s", phone.compact(good(), { high: true }));
      await fine("a padded header", phone.compact(good(), { pad: true }));
      await fine("claims it does not know", phone.compact({ ...good(), more: true }, { header: { more: 1 } }));
      await fine("behind a proxy that spoke TLS", phone.compact({ ...good(), htu: "https://127.0.0.1:3773/oauth/token" }), {
        "x-forwarded-proto": "https",
      });
      await fine("a host with a name and a default port", phone.compact({ ...good(), htu: "http://box.example/oauth/token" }), {
        host: "Box.Example:80",
      });

      await exchange(t, "nonsense", tokenProof(t, phone), "a good proof, no such code");
      await exchange(t, await code(t, cookie, { scopes: ["orchestration:read"] }), tokenProof(t, phone), "nothing granted", {
        scope: "terminal:operate",
      });
      await exchange(t, await code(t, cookie), tokenProof(t, phone), "a scope that is none", { scope: 'a"b' });
    },
  },

  /** Every request with a bound token needs its own proof by the token's key. */
  "dpop-requests": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const phone = makeKey("phone");
      const thief = makeKey("thief");
      const token = await paired(t, cookie, phone);
      const path = "/api/auth/websocket-ticket/rpc";
      const post = (headers, note) => ticketFor(t, headers, note);
      const good = (extra) => claims(t, phone, "POST", path, { ath: hashOf(token), ...extra });
      const sent = (proof) => ({ authorization: `DPoP ${token}`, dpop: proof });

      const once = dpop(t, phone, token, "GET", "/api/auth/session");
      await t.get("/api/auth/session", once, "with its proof");
      await t.get("/api/auth/session", once, "the same proof again");
      await me(t, phone, token, "a new proof");

      await post(sent(phone.compact(good())), "a good proof");
      const used = phone.compact(good());
      await post(sent(used), "once");
      await post(sent(used), "twice");
      await t.get("/probe/rpc", sent(used), "and nowhere else");
      await post({ authorization: `DPoP ${token}` }, "no proof");
      await post(sent(""), "an empty proof");
      await post(sent("nonsense"), "no proof at all");
      await post({ authorization: `Bearer ${token}` }, "as a bearer token");
      await post({ authorization: `Bearer ${token}`, dpop: phone.compact(good()) }, "as a bearer token with a proof");
      await post({ cookie: `${t.cookieName}=${token}` }, "as a cookie");
      await post(
        { cookie: `${t.cookieName}=${token}`, ...sent(phone.compact(good())) },
        "as a cookie and in its own scheme",
      );
      await post(dpop(t, thief, token, "POST", path), "someone else's key");
      await post(sent(thief.compact(good(), { header: { jwk: phone.jwk } })), "its key shown, another's signature");
      await post(sent(phone.compact(good({ htm: "GET" }))), "another method");
      await post(sent(phone.compact(good({ htu: `${ORIGIN}/api/auth/websocket-ticket/media` }))), "another address");
      await post(sent(prove(t, phone, "POST", path)), "no hash of the token");
      await post(sent(phone.compact(good({ ath: hashOf("another token") }))), "the hash of another token");
      await post(sent(phone.compact(good({ iat: Math.floor(t.now() / 1000) - 301 }))), "old");
      await post(sent(phone.compact(good({ iat: Math.floor(t.now() / 1000) + 302 }))), "from the future");

      await t.get(
        "/probe/rpc?x=1#y",
        dpop(t, phone, token, "GET", "/probe/rpc"),
        "the query is no part of the address",
      );
      await t.post("/api/auth/pairing-token", {}, dpop(t, phone, token, "POST", "/api/auth/pairing-token"), "a bound caller makes a code");

      const bearer = (await exchange(t, await code(t, cookie), {}, "a token that is not bound")).json().access_token;
      await t.get("/probe/rpc", { authorization: `DPoP ${bearer}` }, "an unbound token in the DPoP scheme");
      await t.get("/probe/rpc", dpop(t, phone, bearer, "GET", "/probe/rpc"), "and with a proof");
      await t.get("/probe/rpc", { authorization: `Bearer ${bearer}`, dpop: "nonsense" }, "a header nobody asked for");
      await t.get("/probe/rpc", { cookie, authorization: `DPoP ${token}` }, "a cookie, and another's bound token");
      t.advance(HOUR);
      await me(t, phone, token, "an hour later");
    },
  },

  /** A session of a pairing link renews as long as its device comes back within 30 days. */
  "dpop-renewal": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const own = (await t.get("/api/auth/session", { cookie })).json().sessionId;
      const phone = makeKey("phone");
      const thief = makeKey("thief");
      const token = await paired(t, cookie, phone);
      const plain = (await exchange(t, await code(t, cookie), {}, "not bound")).json().access_token;
      const startup = (await exchange(t, await t.startup(), tokenProof(t, phone), "bound, not renewable")).json()
        .access_token;
      const watcher = await t.subscribe(own);

      t.advance(MINUTE);
      const early = (await renew(t, token, tokenProof(t, phone), "renewed before its time")).json().access_token;
      await watcher.drain();
      await me(t, phone, token, "the old one is still good");
      await me(t, phone, early, "so is the new one");

      const used = tokenProof(t, phone);
      await renew(t, token, used, "renewed again");
      await watcher.drain();
      await renew(t, token, used, "the same proof");
      await renew(t, token, tokenProof(t, thief), "someone else's key");
      await renew(t, token, {}, "no proof");
      await renew(t, token, { dpop: "nonsense" }, "a broken proof");
      await renew(t, plain, tokenProof(t, phone), "a token that is not bound");
      await renew(t, startup, tokenProof(t, phone), "a session that does not renew");
      await renew(t, "nonsense", tokenProof(t, phone), "no token");
      await renew(t, `${token}x`, tokenProof(t, phone), "a token that was changed");
      const ticket = (await boundTicket(t, phone, token)).json().ticket;
      await renew(t, ticket, tokenProof(t, phone), "a ticket");
      await renew(t, token, tokenProof(t, phone), "asking for scopes", { scope: "orchestration:read" });
      await watcher.drain();

      t.advance(HOUR);
      await me(t, phone, token, "expired");
      await t.get("/probe/rpc", dpop(t, phone, token, "GET", "/probe/rpc"), "expired");
      const late = (await renew(t, token, tokenProof(t, phone), "an expired token renews")).json().access_token;
      await me(t, phone, late);
      await me(t, phone, token, "the old one stays expired");

      t.advance(29 * DAY);
      const month = (await renew(t, token, tokenProof(t, phone), "back within the month, with the first token")).json()
        .access_token;
      await me(t, phone, month);
      t.advance(29 * DAY);
      const next = (await renew(t, month, tokenProof(t, phone), "the month starts again")).json().access_token;
      await watcher.drain();
      t.advance(30 * DAY);
      await renew(t, next, tokenProof(t, phone), "thirty days away");
      await me(t, phone, next, "thirty days away");

      const fresh = await paired(t, await pairAdmin(t), phone);
      const admin = await pairAdmin(t);
      const id = (await me(t, phone, fresh)).json().sessionId;
      await t.post("/api/auth/clients/revoke", { sessionId: id }, { cookie: admin });
      await renew(t, fresh, tokenProof(t, phone), "withdrawn");
      await me(t, phone, fresh, "withdrawn");
      await t.get("/probe/rpc", dpop(t, phone, fresh, "GET", "/probe/rpc"), "withdrawn");
      await watcher.close();
    },
  },

  /** The ticket for the command socket is bound like the token that asked. */
  "dpop-tickets": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const phone = makeKey("phone");
      const thief = makeKey("thief");
      const token = await paired(t, cookie, phone);
      const ticket = (await boundTicket(t, phone, token)).json().ticket;
      const socket = `/probe/rpc?wsTicket=${ticket}`;
      const proof = (extra) => prove(t, phone, "GET", "/probe/rpc", { ath: hashOf(ticket), ...extra });
      const inQuery = (value, note) => t.get(`${socket}&dpop=${value}`, {}, note);

      await t.get(socket, {}, "without a proof");
      await inQuery("", "an empty proof");
      await inQuery("nonsense", "no proof");
      await inQuery(prove(t, thief, "GET", "/probe/rpc", { ath: hashOf(ticket) }), "someone else's key");
      await inQuery(proof({ ath: hashOf(token) }), "a proof of the token, not of the ticket");
      await inQuery(proof({ htu: `${ORIGIN}/probe/media` }), "another address");
      await inQuery(proof({ htm: "POST" }), "another method");
      await inQuery(proof({ iat: Math.floor(t.now() / 1000) - 301 }), "old");
      const used = proof();
      await inQuery(used, "the proof in the query");
      await inQuery(used, "the same again");
      await t.get(socket, { dpop: proof() }, "the proof in a header");
      await t.get(`${socket}&dpop=${proof()}`, { dpop: "nonsense" }, "the header is what counts");
      await t.get("/probe/rpc", dpop(t, phone, token, "GET", "/probe/rpc"), "no ticket, the token itself");

      const media = (await boundTicket(t, phone, token, "a ticket for media", "media")).json().ticket;
      await t.get(`/probe/media?wsTicket=${media}`, {}, "media tickets are not bound");
      const old = (await boundTicket(t, phone, token, "the old route's ticket", "")).json().ticket;
      await t.get(`/probe/rpc?wsTicket=${old}`, {}, "nor are those of the old route");
      await t.get(`/probe/media?wsTicket=${ticket}&dpop=${proof()}`, {}, "a ticket for the other route");

      t.advance(5 * MINUTE);
      await inQuery(proof(), "an expired ticket");
      const after = (await boundTicket(t, phone, token)).json().ticket;
      const id = (await me(t, phone, token)).json().sessionId;
      await t.post("/api/auth/clients/revoke", { sessionId: id }, { cookie });
      await t.get(
        `/probe/rpc?wsTicket=${after}&dpop=${prove(t, phone, "GET", "/probe/rpc", { ath: hashOf(after) })}`,
        {},
        "withdrawn",
      );
    },
  },

  /** A code bound to the caller's key, for the same device at another address. */
  "dpop-bound-codes": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const own = (await t.get("/api/auth/session", { cookie })).json().sessionId;
      const phone = makeKey("phone");
      const thief = makeKey("thief");
      const token = await paired(t, cookie, phone);
      const ask = (body, note) =>
        t.post("/api/auth/pairing-token", body, dpop(t, phone, token, "POST", "/api/auth/pairing-token"), note);
      const watcher = await t.subscribe(own);

      const bound = (await ask({ bindToSessionKey: true }, "a code for this device")).json().credential;
      await watcher.drain();
      await t.post("/api/auth/browser-session", { credential: bound }, {}, "no browser can take it");
      await exchange(t, bound, {}, "nor a client without a proof");
      await exchange(t, bound, tokenProof(t, thief), "nor another key");
      const second = (await exchange(t, bound, tokenProof(t, phone), "its own key")).json().access_token;
      await watcher.drain();
      await me(t, phone, second);
      await renew(t, second, tokenProof(t, phone), "and it renews");
      await ask({ bindToSessionKey: true, scopes: ["relay:write", "relay:configure"] }, "a scope it lacks");

      const admin = await code(t, cookie, { scopes: ["access:write", "orchestration:read", "orchestration:operate"] });
      const boss = makeKey("boss");
      const managed = (await exchange(t, admin, tokenProof(t, boss), "a device that may pair others")).json()
        .access_token;
      const asks = (body, note) =>
        t.post("/api/auth/pairing-token", body, dpop(t, boss, managed, "POST", "/api/auth/pairing-token"), note);
      const mine = (await asks({ bindToSessionKey: true, scopes: ["orchestration:read"] })).json().credential;
      await asks({ bindToSessionKey: false }, "not true");
      await asks({ access: "read-only", bindToSessionKey: true }, "an approval code, bound too");
      await asks({ access: "read-only", purpose: "peer-link", bindToSessionKey: true }, "a link's code is not");
      await asks({ scopes: ["orchestration:read"] }, "a code for anyone");
      await t.post("/api/auth/pairing-token", { bindToSessionKey: true }, { cookie }, "a session without a key");

      // A proof counts once, and one that was used spends the code it came with.
      const proof = tokenProof(t, phone);
      await exchange(t, await code(t, cookie), proof, "a proof");
      const spare = await code(t, cookie);
      await exchange(t, spare, proof, "used again with another code");
      await exchange(t, spare, tokenProof(t, phone), "which is now spent");
      await exchange(t, await t.startup(), proof, "a session that does not renew takes it");

      const waiting = (await ask({ bindToSessionKey: true }, "a code not used yet")).json().credential;
      await watcher.drain();
      const id = (await me(t, phone, token)).json().sessionId;
      await t.post("/api/auth/clients/revoke", { sessionId: id }, { cookie }, "every session of the device ends");
      await watcher.drain();
      await exchange(t, waiting, tokenProof(t, phone), "and its codes");
      await me(t, phone, second, "its other session");
      await renew(t, second, tokenProof(t, phone), "its other session");
      await exchange(t, mine, tokenProof(t, boss), "another device keeps its own");
      await t.http("POST", "/api/auth/clients/revoke-others", { headers: { cookie } });
      await me(t, boss, managed, "all others withdrawn");
      await watcher.close();
    },
  },

  /** Devices that come through Connect: at once, or after somebody approved them. */
  "connect-devices": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const own = (await t.get("/api/auth/session", { cookie })).json().sessionId;
      const phone = makeKey("phone");
      const thief = makeKey("thief");
      const watcher = await t.subscribe(own);
      const describe = { client_label: "Phone", client_device_type: "mobile", client_os: "iOS" };
      const enter = (key, made, note, extra = describe) =>
        exchange(t, made.credential, tokenProof(t, key), note, extra);
      const approve = (body, note, headers = { cookie }) =>
        t.post("/api/auth/connect-devices/approve", body, headers, note);

      // Approval off: in at once, for an hour, and remembered.
      const first = await t.connectCode(phone.thumbprint, false, "a device nobody has to approve");
      await watcher.drain();
      await enter(thief, first, "another key does not get in with it");
      await exchange(t, first.credential, {}, "nor does a client without a key");
      await t.post("/api/auth/browser-session", { credential: first.credential }, {}, "nor a browser");
      const token = (await enter(phone, first, "its own key")).json().access_token;
      await watcher.drain();
      await enter(phone, first, "once");
      await me(t, phone, token, "who it is");
      await renew(t, token, tokenProof(t, phone), "its session does not renew");
      const late = await t.connectCode(phone.thumbprint, false);
      t.advance(2 * MINUTE);
      await enter(phone, late, "two minutes later");
      await watcher.drain();

      // Approval on: the known device goes on, another waits.
      const known = await t.connectCode(phone.thumbprint, true, "a device that is known");
      await enter(phone, known, "needs no approval", {});
      await watcher.drain();
      const tablet = makeKey("tablet");
      const made = await t.connectCode(tablet.thumbprint, true, "a device that is not known");
      const id = t.lastId();
      await watcher.drain();
      await enter(thief, made, "another key learns nothing");
      await enter(tablet, made, "waits", { client_label: "Tablet", client_device_type: "tablet" });
      await watcher.drain();
      await enter(tablet, made, "waits still, as it first said it was called", { client_label: "Other" });
      await enter(tablet, made, "a scope it would not get", { scope: "access:write" });
      await watcher.drain();
      await t.connectCode(tablet.thumbprint, true, "asks again and has the same code");
      await t.connectCode(tablet.thumbprint, false, "approval was turned off meanwhile");
      await watcher.drain();

      await approve({ pairingLinkId: id }, "nobody signed in", {});
      const reader = (await exchange(t, await code(t, cookie, { scopes: ["orchestration:read"] }), {})).json();
      await approve({ pairingLinkId: id }, "may not", { authorization: `Bearer ${reader.access_token}` });
      await approve({}, "without the request");
      await approve({ pairingLinkId: "no-such-link" }, "no such request");
      const plain = (await t.post("/api/auth/pairing-token", {}, { cookie })).json();
      await approve({ pairingLinkId: plain.id }, "a pairing link is no request");
      await watcher.drain();
      await approve({ pairingLinkId: id }, "approved");
      await watcher.drain();
      await approve({ pairingLinkId: id }, "approved again");
      await watcher.drain();
      await t.post("/api/auth/pairing-links/revoke", { id }, { cookie }, "too late to refuse");
      const entered = (await enter(tablet, made, "and in", { client_label: "Tablet" })).json().access_token;
      await watcher.drain();
      await me(t, tablet, entered);
      await approve({ pairingLinkId: id }, "a spent request");

      // Refused: the same dead code until it expires.
      const stranger = makeKey("stranger");
      const refused = await t.connectCode(stranger.thumbprint, true, "a stranger");
      const refusedId = t.lastId();
      await enter(stranger, refused, "waits", {});
      await t.post("/api/auth/pairing-links/revoke", { id: refusedId }, { cookie }, "refused");
      await watcher.drain();
      await enter(stranger, refused, "stays out", {});
      await approve({ pairingLinkId: refusedId }, "a refused request");
      await t.connectCode(stranger.thumbprint, true, "asks again and asks nobody");
      await watcher.drain();
      t.advance(10 * MINUTE);
      await t.connectCode(stranger.thumbprint, true, "after ten minutes it asks anew");
      const again = t.lastId();
      t.advance(10 * MINUTE);
      await approve({ pairingLinkId: again }, "nobody came in time");
      await watcher.drain();

      // Withdrawn: sessions and codes end, and it has to ask again.
      const spare = await t.connectCode(tablet.thumbprint, true, "a known device's next code");
      await t.post(
        "/api/auth/connect-devices/revoke",
        { proofKeyThumbprint: tablet.thumbprint },
        { cookie },
        "withdrawn",
      );
      await watcher.drain();
      await me(t, tablet, entered, "its session is over");
      await enter(tablet, spare, "its code too", {});
      const anew = await t.connectCode(tablet.thumbprint, true, "it asks again");
      await enter(tablet, anew, "waits", {});
      await t.http("POST", "/api/auth/clients/revoke-others", { headers: { cookie } });
      await enter(tablet, anew, "gone with all others", {});
      await watcher.drain();
      t.advance(HOUR);
      await me(t, phone, token, "an hour later");
      await watcher.close();
    },
  },

  /** A proof used before the server stopped is refused after it starts again. */
  "dpop-restart": {
    run: async (t) => {
      const cookie = await pairAdmin(t);
      const phone = makeKey("phone");
      const token = await paired(t, cookie, phone);
      const request = dpop(t, phone, token, "GET", "/api/auth/session");
      const exchanged = tokenProof(t, phone);
      await t.get("/api/auth/session", request, "before");
      await renew(t, token, exchanged, "renewed before");
      await t.restart();
      await t.get("/api/auth/session", request, "the same proof after");
      await renew(t, token, exchanged, "the same renewal after");
      await me(t, phone, token, "a new proof");
      t.advance(MINUTE);
      await renew(t, token, tokenProof(t, phone), "and a new renewal");
    },
  },
};

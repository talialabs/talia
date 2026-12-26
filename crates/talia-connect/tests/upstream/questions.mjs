// What an account service, or somebody who pretends to be one, asks.

import * as NodeCrypto from "node:crypto";

const base64url = (value) => Buffer.from(value).toString("base64url");
const TYPES = {
  mint: ["/api/t3-connect/mint-credential", "t3-cloud-mint+jwt", "environment:connect"],
  health: ["/api/t3-connect/health", "t3-cloud-health+jwt", "environment:status"],
};
const DEVICE = "NzbLsXh8uDCcd-6MNwXF4W_7noWXFZAfHkxZsRGC9Xs";

export const questions = async (tools) => {
  const { ask, keys, now, advance, issuer, user, environmentId } = tools;
  let count = 0;

  const claims = (kind, changes = {}) => {
    const seconds = Math.floor(now() / 1000);
    count += 1;
    const all = {
      iss: issuer,
      aud: `t3-env:${environmentId}`,
      sub: user,
      jti: `jti-${count}`,
      iat: seconds,
      exp: seconds + 120,
      environmentId,
      ...(kind === "mint" ? { clientProofKeyThumbprint: DEVICE, cnf: { jkt: DEVICE } } : {}),
      nonce: `nonce-${count}`,
      scope: [TYPES[kind][2]],
      ...changes,
    };
    return Object.fromEntries(Object.entries(all).filter(([, value]) => value !== undefined));
  };
  const seal = (header, payload, key = keys.service) => {
    const text = (value) => (typeof value === "string" ? value : JSON.stringify(value));
    const signed = `${base64url(text(header))}.${base64url(text(payload))}`;
    return `${signed}.${NodeCrypto.sign(null, Buffer.from(signed), key).toString("base64url")}`;
  };
  const note = (kind, changes, header = {}, key) =>
    seal({ alg: "EdDSA", typ: TYPES[kind][1], ...header }, claims(kind, changes), key);
  const post = (kind, words, body, headers = { "content-type": "application/json" }) =>
    ask(`${kind}: ${words}`, {
      path: TYPES[kind][0],
      headers,
      body: typeof body === "string" ? body : JSON.stringify(body),
    });
  const send = (kind, words, proof) => post(kind, words, { proof });

  await send("mint", "not linked", note("mint"));
  await send("health", "not linked", note("health"));
  tools.link();

  for (const kind of ["mint", "health"]) {
    const seconds = Math.floor(now() / 1000);
    const good = note(kind);
    await send(kind, "good", good);
    await send(kind, "the same again", good);
    await send(kind, "a used id with a new nonce", note(kind, { jti: `jti-${count}` }));
    await send(kind, "a used nonce with a new id", note(kind, { nonce: `nonce-${count - 1}` }));
    advance(1000);

    const changed = {
      "another issuer": { iss: "https://elsewhere.example" },
      "a slash after the issuer": { iss: `${issuer}/` },
      "no issuer": { iss: undefined },
      "for another server": { aud: "t3-env:7a11a000-0000-4000-8000-000000000002" },
      "for a list of servers": { aud: [`t3-env:${environmentId}`] },
      "another account": { sub: "user_other" },
      "white space around the account": { sub: ` ${user} ` },
      "no account": { sub: undefined },
      "about another server": { environmentId: "7a11a000-0000-4000-8000-000000000002" },
      "no server": { environmentId: undefined },
      "no id": { jti: undefined },
      "an empty id": { jti: "" },
      "an id that is a number": { jti: 7 },
      "no nonce": { nonce: undefined },
      "a blank nonce": { nonce: "  " },
      "no scope": { scope: undefined },
      "an empty scope": { scope: [] },
      "the scope as a text": { scope: TYPES[kind][2] },
      "the scope of the other question": {
        scope: [TYPES[kind === "mint" ? "health" : "mint"][2]],
      },
      "the scope twice": { scope: [TYPES[kind][2], TYPES[kind][2]] },
      "more than the scope": { scope: [TYPES[kind][2], "environment:maintain"] },
      "good for five minutes": { exp: seconds + 301, iat: seconds + 1 },
      "good for longer": { exp: seconds + 302, iat: seconds + 1 },
      "ends as it starts": { exp: seconds + 1, iat: seconds + 1 },
      "ends before it starts": { exp: seconds, iat: seconds + 1 },
      "from a minute ahead": { iat: seconds + 61 },
      "from more than a minute ahead": { iat: seconds + 62 },
      "ended a minute ago": { iat: seconds - 100, exp: seconds + 1 - 60 },
      "ended less than a minute ago": { iat: seconds - 100, exp: seconds + 1 - 59 },
      "a start that is no whole number": { iat: seconds + 0.5 },
      "a start as text": { iat: String(seconds) },
      "no start": { iat: undefined },
      "no end": { exp: undefined },
      "not good yet": { nbf: seconds + 62 },
      "good in a minute": { nbf: seconds + 61 },
      "good since long": { nbf: 0 },
      "a first moment as text": { nbf: "0" },
      "more than is asked for": { extra: { deep: [1, "two"] } },
    };
    if (kind === "mint") {
      Object.assign(changed, {
        "another key in the confirmation": { cnf: { jkt: "another" } },
        "another key beside the confirmation": { clientProofKeyThumbprint: "another" },
        "no confirmation": { cnf: undefined },
        "an empty confirmation": { cnf: {} },
        "no key": { clientProofKeyThumbprint: undefined },
        "blank keys": { clientProofKeyThumbprint: " ", cnf: { jkt: " " } },
        "white space around the key": { clientProofKeyThumbprint: ` ${DEVICE}` },
        "the id of the device": { deviceId: "device-1" },
        "a blank id of the device": { deviceId: " " },
        "an id of the device that is a number": { deviceId: 1 },
      });
    }
    for (const [words, changes] of Object.entries(changed)) {
      await send(kind, words, note(kind, changes));
    }

    const headers = {
      "a key's name": { kid: "one" },
      "a key's name that is a number": { kid: 1 },
      "a content type": { cty: "json" },
      "a content type that is a number": { cty: 1 },
      "a critical parameter": { crit: ["exp"] },
      "an unencoded payload": { b64: false },
      "a parameter nobody knows": { more: 1 },
      "the kind of the other question": { typ: TYPES[kind === "mint" ? "health" : "mint"][1] },
      "the kind of an answer": { typ: `t3-env-${kind}+jwt` },
      "the kind written out": { typ: `application/${TYPES[kind][1]}` },
      "the kind in capitals": { typ: TYPES[kind][1].toUpperCase() },
      "another kind of medium": { typ: `text/${TYPES[kind][1]}` },
      "no kind": { typ: undefined },
      "no algorithm": { alg: undefined },
      "an algorithm of none": { alg: "none" },
      "another algorithm": { alg: "HS256" },
      "the algorithm in small letters": { alg: "eddsa" },
    };
    for (const [words, header] of Object.entries(headers)) {
      await send(kind, words, note(kind, {}, header));
    }

    const parts = (make) => make(...note(kind).split("."));
    const last = (text, letter) => `${text.slice(0, -1)}${letter}`;
    const odd = {
      "signed by somebody else": note(kind, {}, {}, keys.other),
      "signed by this server": note(kind, {}, {}, keys.server),
      "no signature": parts((head, payload) => `${head}.${payload}.`),
      "two parts": parts((head, payload) => `${head}.${payload}`),
      "four parts": parts((head, payload, sign) => `${head}.${payload}.${sign}.${sign}`),
      "a signature with padding": parts((head, payload, sign) => `${head}.${payload}.${sign}==`),
      "a signature cut short": parts((head, payload, sign) => `${head}.${payload}.${sign.slice(4)}`),
      "a signature with stray bits": parts(
        (head, payload, sign) =>
          `${head}.${payload}.${last(sign, sign.endsWith("A") ? "B" : sign.endsWith("Q") ? "R" : sign.endsWith("g") ? "h" : "x")}`,
      ),
      "other claims under the signature": parts(
        (head, _, sign) => `${head}.${base64url(JSON.stringify(claims(kind)))}.${sign}`,
      ),
      "claims in a list": seal({ alg: "EdDSA", typ: TYPES[kind][1] }, [claims(kind)]),
      "claims that are no JSON": seal({ alg: "EdDSA", typ: TYPES[kind][1] }, "claims"),
      "a header in a list": seal([{ alg: "EdDSA", typ: TYPES[kind][1] }], claims(kind)),
      "no note": "note",
      "white space around the note": ` ${note(kind)}\n`,
    };
    for (const [words, proof] of Object.entries(odd)) await send(kind, words, proof);

    await post(kind, "an empty proof", { proof: "" });
    await post(kind, "a blank proof", { proof: "  " });
    await post(kind, "a proof that is a number", { proof: 1 });
    await post(kind, "no proof", {});
    await post(kind, "a list", [{ proof: note(kind) }]);
    await post(kind, "no JSON", "proof");
    await post(kind, "nothing", "");
    await post(kind, "more beside the proof", { proof: note(kind), more: true });
    const body = () => ({ proof: note(kind) });
    await post(kind, "another content type", body(), { "content-type": "text/plain" });
    await post(kind, "a character set", body(), {
      "content-type": "Application/JSON; charset=utf-8",
    });
    await post(kind, "no content type", body(), {});
    advance(1000);
  }

  const kept = note("health");
  advance(181_000);
  await send("health", "used first after it ended", kept);
  await tools.setApproval(true);
  await send("mint", "good, and new devices are asked about", note("mint"));
  await tools.setApproval(false);
  await send("mint", "good, and no longer", note("mint"));
};

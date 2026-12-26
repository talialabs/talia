// The signatures for phone notices (patch 0011), on T3's own test kit.
import * as Crypto from "node:crypto";

import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Redacted from "effect/Redacted";

import { isPushServiceOrigin } from "../src/webPush/pushServices.ts";
import { readWebPushKey } from "../src/webPush/WebPushSigner.ts";
import * as Story from "../testkit/story/Story.ts";
import { makePushKey, openPushToken } from "./pushKey.ts";

const APPLE = "https://web.push.apple.com";
const PAGE = "https://app.example.test";
const HOUR = 3_600;
const START = "2026-12-26T12:40:00.000Z";

const alice = Story.User.ref("user_alice");
const host = Story.Host.ref("env-alice");
const other = Story.Host.ref("env-other");

type Host = typeof host;
interface Asked {
  readonly path?: Host;
  readonly authorization?: string;
  /** A credential that is known only once the story runs. */
  readonly credential?: () => string;
}
/** The machine asks, with its own credential and for itself unless something else is said. */
const ask = (from: Host, body: unknown, { path = from, authorization, credential }: Asked = {}) =>
  Story.do(`${from.id} asks for ${JSON.stringify(body)}`, (state) =>
    state
      .http("POST", `/v1/environments/${path.id}/web-push-signature`, {
        headers: {
          "content-type": "application/json",
          authorization:
            authorization ??
            `Bearer ${credential?.() ?? state.getLinkedHost(from).environmentCredential}`,
        },
        body: JSON.stringify(body),
      })
      .pipe(Effect.asVoid),
  );
interface Signed {
  readonly publicKey: string;
  readonly signature: string;
}
const answered = (what: string, look: (body: Signed, headers: Headers) => void) =>
  Story.expect(what, ({ lastResponse }) => {
    expect(lastResponse?.status).toBe(200);
    look(lastResponse!.body as Signed, lastResponse!.headers);
  });

const story = (name: string, key: string | undefined, setting: Record<string, unknown> = {}) =>
  Story.make({
    name,
    startTime: START,
    config: {
      pageOrigin: PAGE,
      ...(key === undefined ? {} : { webPushKey: Redacted.make(key) }),
      ...setting,
    },
  });

describe("the closed list of push services", () => {
  it("has the browsers' own, and nothing that only looks like one", () => {
    for (const good of [
      APPLE,
      "https://api.push.apple.com",
      "https://fcm.googleapis.com",
      "https://updates.push.services.mozilla.com",
      "https://wns2-par02p.notify.windows.com",
      "https://sg2p.wns2.notify.windows.com",
    ]) {
      expect([good, isPushServiceOrigin(good)]).toEqual([good, true]);
    }
    for (const bad of [
      "",
      "web.push.apple.com",
      "http://web.push.apple.com",
      "https://web.push.apple.com/",
      "https://web.push.apple.com/a-push-address",
      "https://web.push.apple.com:443",
      "https://web.push.apple.com:8443",
      "https://web.push.apple.com.",
      "https://WEB.push.apple.com",
      "https://web.push.apple.com\n",
      " https://web.push.apple.com",
      "https://somebody@web.push.apple.com",
      "https://web.push.apple.com@example.test",
      "https://web.push.apple.com#.example.test",
      "https://web.push.apple.com.example.test",
      "https://push.apple.com",
      "https://notify.windows.com",
      "https://.notify.windows.com",
      "https://a..notify.windows.com",
      "https://-a.notify.windows.com",
      "https://evilpush.apple.com",
      "https://evilnotify.windows.com",
      "https://www.googleapis.com",
      "https://jmt17.google.com",
      "https://a.fcm.googleapis.com",
      "https://a.updates.push.services.mozilla.com",
      "https://example.test",
      "https://127.0.0.1",
      "https://[::1]",
      "https://localhost",
      `https://${"a.".repeat(100)}notify.windows.com`,
      "*",
    ]) {
      expect([bad, isPushServiceOrigin(bad)]).toEqual([bad, false]);
    }
  });
});

describe("the key", () => {
  it("is read in the form that README.md makes it in, and in no other", () => {
    const good = makePushKey();
    const key = readWebPushKey(Redacted.make(`${good}\n`))!;
    const { x, y } = Crypto.createPrivateKey({
      key: Buffer.from(good, "base64"),
      format: "der",
      type: "pkcs8",
    }).export({ format: "jwk" });
    const point = [Buffer.of(4), Buffer.from(x!, "base64url"), Buffer.from(y!, "base64url")];
    expect(key.publicKey).toBe(Buffer.concat(point).toString("base64url"));

    const bytes = Buffer.from(good, "base64");
    // Its last byte belongs to the public key: the two halves then no longer fit together.
    const changed = Buffer.from(bytes);
    changed[changed.length - 1]! ^= 1;
    const nothing = Buffer.from(bytes);
    nothing.fill(0, 36, 68);
    for (const bad of [
      "",
      "made-up",
      good.slice(0, -4),
      `${good}AAAA`,
      changed.toString("base64"),
      nothing.toString("base64"),
      makePushKey("P-384"),
      makePushKey("secp256k1"),
      Crypto.generateKeyPairSync("ed25519")
        .privateKey.export({ format: "der", type: "pkcs8" })
        .toString("base64"),
    ]) {
      expect(readWebPushKey(Redacted.make(bad))).toBeNull();
    }
  });
});

describe("a linked machine", () => {
  const key = makePushKey();
  const { publicKey } = readWebPushKey(Redacted.make(key))!;
  const linked = [...Story.User.link(alice, host), Story.ok()];
  let first: Signed | undefined;

  it.effect("gets a signature for one push service, for half a day at most", () =>
    story("sign", key)(
      linked,
      ask(host, { audience: APPLE }),
      answered("the signature, the public key, and nothing else", (body, headers) => {
        expect(Object.keys(body).sort()).toEqual(["publicKey", "signature"]);
        expect(headers.get("cache-control")).toBe("no-store");
        expect(body.publicKey).toBe(publicKey);
        const { header, claims } = openPushToken(body);
        expect(header).toEqual({ typ: "JWT", alg: "ES256" });
        const now = Date.parse(START) / 1_000;
        // From the full hour before: 12:00 and half a day.
        expect(claims).toEqual({ aud: APPLE, sub: PAGE, exp: now - 40 * 60 + 12 * HOUR });
        expect(claims.exp - now).toBeLessThanOrEqual(12 * HOUR);
        first = body;
      }),
      Story.advance("19 minutes"),
      ask(host, { audience: APPLE }),
      answered("the same one within the hour", (body) => expect(body).toEqual(first)),
      Story.advance("1 minute"),
      ask(host, { audience: APPLE }),
      answered("another one after it", (body) => {
        expect(openPushToken(body).claims.exp).toBe(openPushToken(first!).claims.exp + HOUR);
      }),
      ask(host, { audience: "https://fcm.googleapis.com" }),
      answered("one for another push service", (body) => {
        expect(openPushToken(body).claims.aud).toBe("https://fcm.googleapis.com");
      }),
      ask(host, {}),
      answered("the public key alone", (body) => expect(body).toEqual({ publicKey })),
    ),
  );

  it.effect("gets none for any other address", () =>
    story("audience", key)(
      linked,
      ...["https://example.test", `${APPLE}/a-push-address`, "https://127.0.0.1"].flatMap(
        (audience) => [
          ask(host, { audience }),
          Story.status(400, {
            code: "web_push_audience_invalid",
            message: "Phone notices go only to the push services of the browsers.",
          }),
        ],
      ),
      ...[ask(host, { audience: null }), Story.status(400)],
      ...[ask(host, { audience: [APPLE] }), Story.status(400)],
    ),
  );

  it.effect("asks with its own credential, for itself, and only while it is linked", () => {
    const refused = Story.status(401);
    const withSessionOf = Story.do("the page's own sign-in asks", (state) =>
      state
        .http("POST", `/v1/environments/${host.id}/web-push-signature`, {
          headers: {
            "content-type": "application/json",
            authorization: `Bearer ${state.ensureUser(alice).sessionToken}`,
          },
          body: JSON.stringify({ audience: APPLE }),
        })
        .pipe(Effect.asVoid),
    );
    return story("who", key)(
      linked,
      ...[Story.User.link(alice, other), Story.ok()],
      ...[ask(host, { audience: APPLE }, { path: other }), refused],
      ...[ask(host, {}, { path: other }), refused],
      ...[ask(host, { audience: APPLE }, { authorization: "Bearer t3env_made_up" }), refused],
      ...[ask(host, { audience: APPLE }, { authorization: "" }), refused],
      ...[withSessionOf, refused],
      ...[ask(host, { audience: APPLE }), Story.ok()],
      ...[Story.User.unlink(alice, host), Story.ok({ ok: true })],
      // As at the service's other addresses for machines, a good credential is remembered this long.
      Story.advance("31 seconds"),
      ...[ask(host, { audience: APPLE }), refused],
      ...[ask(other, { audience: APPLE }), Story.ok()],
    );
  });

  it.effect("is told to wait when it asks too often, each machine for itself", () =>
    story("often", key)(
      linked,
      ...[Story.User.link(alice, other), Story.ok()],
      Story.do("the limit is reached for whoever asks first", ({ ctx }) =>
        Effect.sync(() => {
          let first: string | undefined;
          ctx.rateLimits.allowWebPushSignature = (asked) => asked !== (first ??= asked);
        }),
      ),
      ask(host, { audience: APPLE }),
      Story.status(429, { code: "web_push_rate_limited", retryAfterSeconds: 60 }),
      Story.expect("when to come back", ({ lastResponse }) => {
        expect(lastResponse?.headers.get("retry-after")).toBe("60");
      }),
      ...[ask(other, { audience: APPLE }), Story.ok()],
    ),
  );

  it.effect("does not lose its share to another account that links the same id", () => {
    const bob = Story.User.ref("user_bob");
    const impostor = Story.Host.impostorOf(host);
    const asked = new Map<string, number>();
    const tooOften = Story.status(429, { code: "web_push_rate_limited" });
    // The kit knows a linked machine by its id, so the second one takes the place of the first there.
    let own = "";
    const credential = () => own;
    return story("same id", key)(
      linked,
      Story.do("the machine keeps its credential", (state) =>
        Effect.sync(() => {
          own = state.getLinkedHost(host).environmentCredential!;
        }),
      ),
      ...[Story.User.link(bob, impostor), Story.ok()],
      Story.do("each may ask twice", ({ ctx }) =>
        Effect.sync(() => {
          ctx.rateLimits.allowWebPushSignature = (who) => {
            asked.set(who, (asked.get(who) ?? 0) + 1);
            return asked.get(who)! <= 2;
          };
        }),
      ),
      ...[ask(impostor, {}), Story.ok(), ask(impostor, {}), Story.ok()],
      ...[ask(impostor, {}), tooOften],
      ...[ask(host, { audience: APPLE }, { credential }), Story.ok()],
      ...[ask(host, {}, { credential }), Story.ok()],
      ...[ask(host, {}, { credential }), tooOften],
      Story.expect("two were counted", () => {
        expect([...asked.values()]).toEqual([3, 3]);
      }),
    );
  });

  it.effect.each([
    ["no key", undefined],
    ["a setting that is no key", "made-up-and-not-a-key"],
  ] as const)("is told in words that the service has %s, and all else works", ([, setting]) => {
    const unavailable = Story.status(503, {
      code: "web_push_not_configured",
      message: "This Talia Connect has no key for phone notices.",
    });
    return story("no key", setting)(
      linked,
      ...[ask(host, { audience: APPLE }), unavailable],
      Story.expect("not what stands there instead", ({ lastResponse }) => {
        expect(lastResponse?.text).not.toContain("made-up");
      }),
      ...[ask(host, {}), unavailable],
      ...[Story.Host.wakeHooks(host), Story.ok()],
      ...[Story.User.unlink(alice, host), Story.ok({ ok: true })],
    );
  });
});

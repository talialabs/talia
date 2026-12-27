// Signing the app of a lost computer out from another device, on T3's own test kit: who may, what the lost
// app and a copy of its sign-in can still do afterwards, and what goes on as before.
import { hostKeyThumbprint } from "@t3tools/shared/hostRequest";
import { describe, expect, it } from "@effect/vitest";
import { sql } from "drizzle-orm";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";

import { appSignInText } from "../src/accounts/AppSignIns.ts";
import * as IdentityProvider from "../src/auth/IdentityProvider.ts";
import { relayAppSignIns } from "../src/persistence/schema.ts";
import * as RelayRuntime from "../src/runtime.ts";
import * as Crypto from "../testkit/story/Crypto.ts";
import type * as Runner from "../testkit/story/Runner.ts";
import * as Story from "../testkit/story/Story.ts";

const alice = Story.User.ref("user_alice");
const bob = Story.User.ref("user_bob");
const host = Story.Host.ref("env-alice");
const appOAuthClientId = "app";
const cliOAuthClientId = "command-line";

/** The service as the page, the command line and apps with keys of their own use it. */
const parties = (state: Runner.StoryState) => {
  const page = state.ensureUser(alice).sessionToken;
  const stranger = state.ensureUser(bob).sessionToken;
  const signedInWith = (clientId: string) => {
    const token = `oauth of ${clientId}`.replaceAll(" ", "-");
    const found = { sub: alice.userId, clientId } as { readonly sub: string };
    state.ctx.identity.oauthTokens.set(token, found);
    return token;
  };
  const app = signedInWith(appOAuthClientId);
  const command = signedInWith(cliOAuthClientId);

  const ask = (method: string, path: string, bearer: string, body?: unknown, dpop?: string) =>
    state.http(method, path, {
      headers: {
        authorization: `Bearer ${bearer}`,
        ...(body === undefined ? {} : { "content-type": "application/json" }),
        ...(dpop === undefined ? {} : { dpop }),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
  const base = "/v1/client/app-sign-ins";
  const codeFor = (key: string, bearer = page) => ask("POST", base, bearer, { key });
  const end = (key: string, bearer = page) => ask("DELETE", `${base}/${key}`, bearer);
  const list = (bearer = page, dpop?: string) => ask("GET", base, bearer, undefined, dpop);
  const listed = list().pipe(
    Effect.map(({ status, body }) => {
      expect(status).toBe(200);
      return (body as { readonly apps: ReadonlyArray<Record<string, unknown>> }).apps;
    }),
  );
  const code = (key: string) =>
    codeFor(key).pipe(
      Effect.map(({ status, body }) => {
        expect(status).toBe(200);
        return (body as { readonly code: string }).code;
      }),
    );

  /** One computer: a key that stays the same. */
  const computer = (key = Crypto.makeTestDpopKey()) => {
    const proof = (method: string, path: string, accessToken?: string) =>
      state.nowSeconds.pipe(
        Effect.map((iat) =>
          key.signProof({
            method,
            url: `${Crypto.TEST_RELAY_ISSUER}${path}`,
            iat,
            ...(accessToken === undefined ? {} : { accessToken }),
          }),
        ),
      );
    let access = "";
    const signIn = Effect.fnUntraced(function* (
      more: Record<string, string> = {},
      subject: string = app,
    ) {
      const path = "/v1/client/dpop-token";
      const answer = yield* state.http("POST", path, {
        headers: {
          "content-type": "application/x-www-form-urlencoded",
          dpop: yield* proof("POST", path),
        },
        body: new URLSearchParams({
          grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
          subject_token: subject,
          subject_token_type: "urn:ietf:params:oauth:token-type:jwt",
          requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
          resource: Crypto.TEST_RELAY_ISSUER,
          scope: "environment:connect environment:status",
          client_id: "t3-web",
          ...more,
        }).toString(),
      });
      if (answer.status === 200) {
        access = (answer.body as { readonly access_token: string }).access_token;
      }
      return answer;
    });
    const use = Effect.fnUntraced(function* (what: "connect" | "status") {
      const path = `/v1/environments/${host.id}/${what}`;
      const body = JSON.stringify({ clientProofKeyThumbprint: key.thumbprint });
      return yield* state.http("POST", path, {
        headers: {
          authorization: `DPoP ${access}`,
          dpop: yield* proof("POST", path, access),
          "content-type": "application/json",
        },
        ...(what === "connect" ? { body } : {}),
      });
    });
    /** Its list of machines, with its key shown beside its sign-in. */
    const machines = Effect.fnUntraced(function* () {
      const path = "/v1/environments";
      return yield* ask("GET", path, app, undefined, yield* proof("GET", path, app));
    });
    return { key: key.thumbprint, proof, signIn, use, machines };
  };
  return { ask, app, command, page, stranger, codeFor, code, end, list, listed, computer };
};

const refusal = (appSignIn: "ended" | "unconfirmed") => ({
  status: 401,
  body: { code: "auth_invalid", reason: "invalid_bearer", appSignIn },
});
const plays = <E>(
  name: string,
  play: (all: ReturnType<typeof parties>, state: Runner.StoryState) => Effect.Effect<void, E>,
) =>
  it.effect(name, () =>
    Story.make({
      name,
      startTime: "2026-08-25T12:00:00.000Z",
      config: { appOAuthClientId, cliOAuthClientId },
    })(
      Story.User.link(alice, host),
      Story.User.exists(bob),
      Story.do(name, (state) => play(parties(state), state)),
    ),
  );
const rows = (state: Runner.StoryState) =>
  Effect.promise(async () => state.ctx.db.select().from(relayAppSignIns));

describe("the computers that the app is signed in on", () => {
  plays("are listed, also with an app of today, and a page is not one", ({ computer, ...all }) =>
    Effect.gen(function* () {
      const [old, laptop, browser] = [computer(), computer(), computer()];
      expect(yield* old.signIn()).toMatchObject({ status: 200 });
      expect(yield* browser.signIn({}, all.page)).toMatchObject({ status: 200 });
      yield* TestClock.adjust("1 hour");
      const app_code = yield* all.code(laptop.key);
      expect(yield* all.listed).toHaveLength(1);
      yield* laptop.signIn({ app_code, app_name: " Made-up\u202e\n laptop ", app_system: "macOS" });
      yield* TestClock.adjust("1 hour");
      expect(yield* laptop.signIn({ app_name: "Another name" })).toMatchObject({ status: 200 });
      const [first, then, last] = ["12:00", "13:00", "14:00"].map(
        (time) => `2026-08-25T${time}:00.000Z`,
      );
      expect(yield* all.listed).toEqual([
        {
          key: laptop.key,
          ...{ name: "Made-up laptop", system: "macOS", confirmed: true, endedAt: null },
          ...{ firstUsedAt: then, lastUsedAt: last },
        },
        {
          key: old.key,
          ...{ name: null, system: null, confirmed: false, endedAt: null },
          ...{ firstUsedAt: first, lastUsedAt: first },
        },
      ]);
    }),
  );

  plays("are the person's own, and only the page may sign one out", (all) =>
    Effect.gen(function* () {
      const laptop = all.computer();
      yield* laptop.signIn();
      const refused = { status: 401, body: { reason: "not_authorized" } };
      for (const other of [all.app, all.command]) {
        expect(yield* all.end(laptop.key, other)).toMatchObject(refused);
        expect(yield* all.codeFor(laptop.key, other)).toMatchObject(refused);
      }
      expect(yield* all.list(all.app)).toMatchObject({ status: 200, body: { apps: [{}] } });
      expect(yield* all.list(all.command)).toMatchObject(refused);
      expect(yield* all.list(all.stranger)).toMatchObject({ status: 200, body: { apps: [] } });
      expect(yield* all.end(laptop.key, all.stranger)).toMatchObject({ body: { ok: false } });
      expect(yield* laptop.signIn()).toMatchObject({ status: 200 });
      expect(yield* all.codeFor("not a key")).toMatchObject({ status: 400 });
    }),
  );
});

describe("a computer that was signed out", () => {
  plays("is out at once and for good, and so is a copy of its sign-in", (all) =>
    Effect.gen(function* () {
      const [lost, desk, old, spare] = [
        all.computer(),
        all.computer(),
        all.computer(),
        all.computer(),
      ];
      const browser = all.computer();
      for (const one of [lost, desk]) yield* one.signIn({ app_code: yield* all.code(one.key) });
      // The spare key is one that somebody registered with a copy, before the person knew.
      for (const one of [old, spare]) yield* one.signIn();
      yield* browser.signIn({}, all.page);
      for (const one of [lost, desk, old, spare, browser]) {
        expect(yield* one.use("connect")).toMatchObject({ status: 200 });
      }
      expect(yield* all.ask("GET", "/v1/environments", all.app)).toMatchObject({ status: 200 });

      expect(yield* all.end(lost.key)).toMatchObject({ status: 200, body: { ok: true } });
      for (const what of ["connect", "status"] as const) {
        expect(yield* lost.use(what)).toMatchObject(refusal("ended"));
        expect(yield* spare.use(what)).toMatchObject(refusal("unconfirmed"));
        expect(yield* old.use(what)).toMatchObject(refusal("unconfirmed"));
        for (const one of [desk, browser]) {
          expect(yield* one.use(what)).toMatchObject({ status: 200 });
        }
      }
      expect(yield* lost.signIn()).toMatchObject(refusal("ended"));
      expect(yield* lost.signIn({}, all.page)).toMatchObject(refusal("ended"));
      for (const one of [spare, old, all.computer()]) {
        expect(yield* one.signIn()).toMatchObject(refusal("unconfirmed"));
        expect(yield* one.signIn({ app_code: "made up" })).toMatchObject(refusal("unconfirmed"));
      }
      expect(yield* desk.signIn()).toMatchObject({ status: 200 });
      expect(yield* browser.signIn({}, all.page)).toMatchObject({ status: 200 });

      // The list of machines and all that changes it, too.
      for (const [method, path] of [
        ["GET", "/v1/environments"],
        ["DELETE", `/v1/client/environment-links/${host.id}`],
        ["GET", "/v1/client/app-sign-ins"],
      ] as const) {
        expect(yield* all.ask(method, path, all.app)).toMatchObject(refusal("unconfirmed"));
      }
      expect(yield* lost.machines()).toMatchObject(refusal("ended"));
      expect(yield* spare.machines()).toMatchObject(refusal("unconfirmed"));
      expect(yield* desk.machines()).toMatchObject({ status: 200 });
      const path = "/v1/environments";
      const ofAnother = yield* desk.proof("GET", path, all.page);
      expect(yield* all.ask("GET", path, all.app, undefined, ofAnother)).toMatchObject({
        status: 401,
        body: { reason: "invalid_dpop", dpopFailureReason: "token_mismatch" },
      });
      expect(yield* all.ask("GET", path, all.command)).toMatchObject({ status: 200 });
      expect(yield* all.ask("GET", path, all.page)).toMatchObject({ status: 200 });

      // No code brings its key back. The computer itself comes back with a new one, and so does an old app.
      expect(yield* all.codeFor(lost.key)).toMatchObject({ status: 200, body: { code: null } });
      for (const one of [all.computer(), old]) {
        const app_code = yield* all.code(one.key);
        expect(yield* one.signIn({ app_code })).toMatchObject({ status: 200 });
        expect(yield* one.use("connect")).toMatchObject({ status: 200 });
      }
      yield* TestClock.adjust("400 days");
      expect(yield* lost.signIn()).toMatchObject(refusal("ended"));
      const { endedAt } = (yield* all.listed).find(({ key }) => key === lost.key)!;
      expect(yield* all.end(lost.key)).toMatchObject({ body: { ok: true } });
      expect((yield* all.listed).find(({ key }) => key === lost.key)).toMatchObject({ endedAt });
    }),
  );
});

describe("a machine that asks to join the account", () => {
  plays("does not get in later because the lost app had approved it", (all, state) =>
    Effect.gen(function* () {
      const lost = all.computer();
      yield* lost.signIn();
      const machine = Story.Host.ref("env-asks");
      const theirs = Story.Host.ref("env-bob-asks");
      const linked = Effect.fnUntraced(function* (asks: Runner.HostRef) {
        yield* Story.Host.pollEnrollment(asks).run(state);
        const answer = state.lastResponse;
        if (state.getEnrollment(asks).challenge !== null) {
          yield* Story.Host.linkEnrollment(asks).run(state);
        }
        return { polled: answer, last: state.lastResponse };
      });
      const approve = (bearer: string) =>
        all.ask(
          "POST",
          `/v1/client/host-requests/${state.getEnrollment(machine).requestId}/approve`,
          bearer,
          { hostKeyThumbprint: hostKeyThumbprint(state.ensureHost(machine).publicKeyPem) },
        );
      const asks = Story.Host.requestEnrollment(machine, { address: "user_alice@example.test" });
      yield* asks.run(state);
      expect(yield* approve(all.app)).toMatchObject({ status: 200, body: { status: "approved" } });
      // Somebody else's approval has nothing to do with it.
      yield* Story.Host.requestEnrollment(theirs, { address: "user_bob@example.test" }).run(state);
      yield* Story.User.approveHostRequest(bob, theirs).run(state);
      expect(state.lastResponse).toMatchObject({ status: 200 });

      // It has a challenge already, and does not use it before the press.
      yield* Story.Host.pollEnrollment(machine).run(state);
      const { challenge } = state.getEnrollment(machine);
      expect(challenge).not.toBeNull();
      yield* all.end(lost.key);
      yield* Story.Host.linkEnrollment(machine).run(state);
      expect(state.lastResponse).toMatchObject({ status: 409 });
      state.getEnrollment(machine).challenge = null;

      yield* TestClock.adjust("6 days");
      expect(yield* linked(machine)).toMatchObject({
        polled: { status: 200, body: { status: "rejected", challenge: null } },
      });
      expect(yield* approve(all.app)).toMatchObject(refusal("unconfirmed"));
      expect(yield* linked(theirs)).toMatchObject({ last: { status: 200 } });

      // The person lets it in, when it was theirs: it asks once more.
      yield* asks.run(state);
      expect(yield* approve(all.page)).toMatchObject({ status: 200 });
      expect(yield* linked(machine)).toMatchObject({ last: { status: 200 } });
    }),
  );
});

describe("an approval that is under way when a computer is signed out", () => {
  const machine = Story.Host.ref("env-asks");
  /** The approval comes first, `meanwhile` happens while Clerk is asked for the addresses, and then it goes on. */
  const approveDuring = <E>(
    all: ReturnType<typeof parties>,
    state: Runner.StoryState,
    by: { readonly bearer: string; readonly computer?: ReturnType<typeof all.computer> },
    meanwhile: Effect.Effect<unknown, E>,
  ) =>
    Effect.gen(function* () {
      yield* Story.Host.requestEnrollment(machine, { address: "user_alice@example.test" }).run(
        state,
      );
      const path = `/v1/client/host-requests/${state.getEnrollment(machine).requestId}/approve`;
      const dpop = by.computer ? yield* by.computer.proof("POST", path, by.bearer) : undefined;
      const body = { hostKeyThumbprint: hostKeyThumbprint(state.ensureHost(machine).publicKeyPem) };
      const clerk = Context.get(state.ctx.runtimeContext, IdentityProvider.IdentityProvider);
      const { getUserEmails } = clerk;
      const [asked, answers] = [yield* Deferred.make<void>(), yield* Deferred.make<void>()];
      Object.assign(clerk, {
        getUserEmails: (userId: string) =>
          Deferred.succeed(asked, undefined).pipe(
            Effect.andThen(Deferred.await(answers)),
            Effect.andThen(getUserEmails(userId)),
          ),
      });
      const approving = yield* Effect.forkChild(all.ask("POST", path, by.bearer, body, dpop));
      yield* Deferred.await(asked);
      Object.assign(clerk, { getUserEmails });
      yield* meanwhile;
      yield* Deferred.succeed(answers, undefined);
      return yield* Fiber.join(approving);
    });
  const comesLater = Effect.fnUntraced(function* (state: Runner.StoryState) {
    yield* TestClock.adjust("6 days");
    yield* Story.Host.pollEnrollment(machine).run(state);
    const { challenge } = state.getEnrollment(machine);
    if (challenge !== null) yield* Story.Host.linkEnrollment(machine).run(state);
    return challenge !== null && state.lastResponse?.status === 200;
  });

  plays("is refused to an app that did not have to show a key yet", (all, state) =>
    Effect.gen(function* () {
      const lost = all.computer();
      yield* lost.signIn();
      const press = Effect.gen(function* () {
        expect(yield* all.end(lost.key)).toMatchObject({ status: 200, body: { ok: true } });
      });
      expect(yield* approveDuring(all, state, { bearer: all.app }, press)).toMatchObject(
        refusal("unconfirmed"),
      );
      expect(yield* comesLater(state)).toBe(false);
    }),
  );

  plays("is refused to the one that has shown the key that ends", (all, state) =>
    Effect.gen(function* () {
      const [first, lost] = [all.computer(), all.computer()];
      yield* first.signIn();
      yield* lost.signIn({ app_code: yield* all.code(lost.key) });
      yield* all.end(first.key);
      const by = { bearer: all.app, computer: lost };
      expect(yield* approveDuring(all, state, by, all.end(lost.key))).toMatchObject(
        refusal("ended"),
      );
      expect(yield* comesLater(state)).toBe(false);
    }),
  );

  plays("goes on for the person's other computer, and on the page", (all, state) =>
    Effect.gen(function* () {
      const [first, second, third, desk] = [
        all.computer(),
        all.computer(),
        all.computer(),
        all.computer(),
      ];
      for (const one of [first, second, third]) yield* one.signIn();
      yield* desk.signIn({ app_code: yield* all.code(desk.key) });
      yield* all.end(first.key);
      const approved = { status: 200, body: { status: "approved" } };
      const by = { bearer: all.app, computer: desk };
      expect(yield* approveDuring(all, state, by, all.end(second.key))).toMatchObject(approved);
      // The next press takes that one back, as it does not know whose it was. A press that ends nothing does not.
      const poll = Story.Host.pollEnrollment(machine);
      yield* all.end(second.key);
      yield* all.end(all.computer().key);
      yield* poll.run(state);
      expect(state.lastResponse).toMatchObject({ body: { status: "approved" } });
      const page = { bearer: all.page };
      yield* all.end(third.key);
      yield* poll.run(state);
      expect(state.lastResponse).toMatchObject({ body: { status: "rejected" } });
      expect(yield* approveDuring(all, state, page, all.end(desk.key))).toMatchObject(approved);
      expect(yield* comesLater(state)).toBe(true);
    }),
  );
});

describe("the code that confirms an app", () => {
  plays("is for one key, once, for ten minutes, and is not stored", (all, state) =>
    Effect.gen(function* () {
      const [lost, laptop, thief] = [all.computer(), all.computer(), all.computer()];
      yield* lost.signIn();
      yield* all.end(lost.key);
      const seen = yield* all.code(laptop.key);
      expect(JSON.stringify(yield* rows(state))).not.toContain(seen);
      const no = refusal("unconfirmed");
      expect(yield* thief.signIn({ app_code: seen })).toMatchObject(no);
      expect(yield* laptop.signIn({ app_code: `${seen}x` })).toMatchObject(no);
      yield* TestClock.adjust("10 minutes");
      expect(yield* laptop.signIn({ app_code: seen })).toMatchObject(no);
      // Two sign-ins of one app at once: the later code counts.
      const earlier = yield* all.code(laptop.key);
      const app_code = yield* all.code(laptop.key);
      expect(yield* laptop.signIn({ app_code: earlier })).toMatchObject(no);
      expect(yield* laptop.signIn({ app_code })).toMatchObject({ status: 200 });
      // The answer was lost on its way, so the app asks again.
      expect(yield* laptop.signIn({ app_code })).toMatchObject({ status: 200 });
      expect((yield* rows(state)).every(({ codeHash }) => codeHash === null)).toBe(true);
    }),
  );

  plays("ends when any computer is signed out", (all) =>
    Effect.gen(function* () {
      const [lost, thief] = [all.computer(), all.computer()];
      yield* lost.signIn({ app_code: yield* all.code(lost.key) });
      const app_code = yield* all.code(thief.key);
      yield* all.end(lost.key);
      expect(yield* thief.signIn({ app_code })).toMatchObject(refusal("unconfirmed"));
    }),
  );
});

describe("the table", () => {
  plays("keeps no sign-in that was not finished, and does not fill up", (all, state) =>
    Effect.gen(function* () {
      for (let more = 0; more < 12; more++) yield* all.code(all.computer().key);
      expect(yield* rows(state)).toHaveLength(10);
      yield* TestClock.adjust("10 minutes");
      yield* state.ctx.runCron();
      expect(yield* rows(state)).toHaveLength(0);

      for (let more = 0; more < 50; more++) {
        expect(yield* all.computer().signIn()).toMatchObject({ status: 200 });
      }
      const next = all.computer();
      expect(yield* next.signIn()).toMatchObject(refusal("unconfirmed"));
      const app_code = yield* all.code(next.key);
      expect(yield* next.signIn({ app_code })).toMatchObject({ status: 200 });
    }),
  );

  plays("forgets a deleted account, also when an app of it comes once more", (all, state) =>
    Effect.gen(function* () {
      const sweep = state.ctx.run(RelayRuntime.runRelayCronAccountDeletions);
      yield* all.computer().signIn();
      const deleted = { type: "user.deleted", data: { id: alice.userId } };
      yield* Story.Webhook.clerk(deleted).run(state);
      yield* TestClock.adjust("1 hour");
      yield* sweep;
      expect(yield* rows(state)).toHaveLength(0);
      yield* all.computer().signIn();
      yield* TestClock.adjust("1 hour");
      yield* sweep;
      expect(yield* rows(state)).toHaveLength(0);
    }),
  );

  plays("missing refuses, and lets nobody in by mistake", (all, state) =>
    Effect.gen(function* () {
      const [desk, browser] = [all.computer(), all.computer()];
      yield* desk.signIn();
      yield* browser.signIn({}, all.page);
      yield* Effect.promise(async () => state.ctx.db.execute(sql`drop table relay_app_sign_ins`));
      const failed = { status: 500, body: { reason: "persistence_failed" } };
      expect(yield* desk.signIn()).toMatchObject(failed);
      expect(yield* desk.use("connect")).toMatchObject(failed);
      expect(yield* desk.machines()).toMatchObject(failed);
      expect(yield* all.ask("GET", "/v1/environments", all.page)).toMatchObject({ status: 200 });
    }),
  );
});

it("a computer's name is one short line", () => {
  expect(appSignInText(undefined, 5)).toBeUndefined();
  expect(appSignInText(" \u0000\t\u200b", 5)).toBeUndefined();
  expect(appSignInText("a\u202eb\n\nc", 80)).toBe("a b c");
  expect(appSignInText("😀".repeat(9), 5)).toBe("😀".repeat(5));
});

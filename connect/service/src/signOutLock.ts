// Two connections to a real Postgres: "Sign out" for a lost computer's app, and an approval by that app
// that is being written at the same moment. The tests with a database in memory have one connection, so
// there each waits for the other anyway. Started by ../test, against a database that is gone afterwards.
//
//   run-in-copy signOutLock.ts       the database is the one in DATABASE_URL
import { PgClient } from "@effect/sql-pg";
import { eq, sql } from "drizzle-orm";
import { makeWithDefaults } from "drizzle-orm/effect-postgres";
import * as Digest from "effect/crypto/Digest";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";

import * as AppSignIns from "../src/accounts/AppSignIns.ts";
import * as RelayDb from "../src/db.ts";
import { relayHostRequests } from "../src/persistence/schema.ts";

const url = process.env["DATABASE_URL"] ?? "";
if (!["127.0.0.1", "localhost"].includes(new URL(url).hostname)) {
  throw new Error("signOutLock: only for a database on this machine");
}

const database = Layer.effect(RelayDb.RelayDb, makeWithDefaults()).pipe(
  Layer.provide(PgClient.layer({ url: Redacted.make(url), maxConnections: 4 })),
);
const services = AppSignIns.layer.pipe(
  Layer.provideMerge(RelayDb.RelayTransactions.layer),
  Layer.provideMerge(database),
  Layer.provide([Digest.layerWebCrypto, SecureRandom.layerWebCrypto]),
);

const program = Effect.gen(function* () {
  const db = yield* RelayDb.RelayDb;
  const { withTransaction } = yield* RelayDb.RelayTransactions;
  const apps = yield* AppSignIns.AppSignIns;
  const requests = relayHostRequests;

  /** An account with one app, and a machine that asks to join it. */
  const account = Effect.fnUntraced(function* (userId: string) {
    const of = { userId, key: userId.padEnd(43, "k") };
    const refused = yield* apps.signIn(of);
    if (refused !== null) throw new Error(`${userId}: the app is not let in: ${refused}`);
    const at = new Date().toISOString();
    yield* db.insert(requests).values({
      requestId: userId,
      environmentId: userId,
      environmentPublicKey: "made-up",
      hostKeyThumbprint: "made-up",
      addressDigest: "made-up",
      managedTunnelsEnabled: true,
      reportedJson: { hostName: "made-up", platform: "linux", arch: "x64", version: "0.0.0" },
      status: "pending",
      createdAt: at,
      lastSeenAt: at,
      expiresAt: new Date(Date.now() + 60_000).toISOString(),
    });
    const status = db
      .select({ status: requests.status })
      .from(requests)
      .where(eq(requests.requestId, userId))
      .pipe(Effect.map((rows) => rows[0]?.status));
    return { of, status };
  });
  /** As the service writes it: asked whether the app is in, and written, in one transaction. */
  const approves = (of: { readonly userId: string; readonly key: string }) =>
    apps.refusalAtWrite(of).pipe(
      Effect.tap((refused) =>
        refused === null
          ? db
              .update(requests)
              .set({ status: "approved", approverUserId: of.userId })
              .where(eq(requests.requestId, of.userId))
          : Effect.void,
      ),
    );
  /** Until somebody waits for a lock that another connection has. */
  const waits = Effect.fnUntraced(function* (what: string) {
    for (let tries = 0; tries < 200; tries += 1) {
      const [row] = yield* db
        .select({ waiting: sql<number>`count(*)::int` })
        .from(sql`pg_locks`)
        .where(sql`locktype = 'advisory' and not granted`);
      if (row?.waiting === 1) return;
      yield* Effect.sleep("25 millis");
    }
    throw new Error(`${what} does not wait`);
  });
  /** Does `first`, and commits it only once `second` waits for that. */
  const meet = Effect.fnUntraced(function* <A, B, E1, E2>(
    first: Effect.Effect<A, E1>,
    second: Effect.Effect<B, E2>,
    what: string,
  ) {
    const done = yield* Deferred.make<void>();
    const goOn = yield* Deferred.make<void>();
    const one = yield* withTransaction(
      first.pipe(
        Effect.tap(() => Deferred.succeed(done, undefined)),
        Effect.tap(() => Deferred.await(goOn)),
      ),
    ).pipe(Effect.forkChild);
    yield* Deferred.await(done);
    const other = yield* Effect.forkChild(second);
    yield* waits(what);
    yield* Deferred.succeed(goOn, undefined);
    return [yield* Fiber.join(one), yield* Fiber.join(other)] as const;
  });
  const is = (found: unknown, wanted: unknown, what: string) => {
    if (JSON.stringify(found) !== JSON.stringify(wanted)) {
      throw new Error(`${what}: ${JSON.stringify(found)} instead of ${JSON.stringify(wanted)}`);
    }
  };

  const early = yield* account("approved-first");
  const first = yield* meet(approves(early.of), apps.end(early.of), "Sign out");
  is(first, [null, true], "an approval, then Sign out");
  is(yield* early.status, "rejected", "an approval that was written just before");

  const late = yield* account("signed-out-first");
  const second = yield* meet(
    apps.end(late.of),
    withTransaction(approves(late.of)),
    "an approval",
  );
  is(second, [true, "ended"], "Sign out, then an approval");
  is(yield* late.status, "pending", "an approval that came just after");

  // Another account does not wait: it is done on a second connection while the first one still has its lock.
  const [one, other] = [yield* account("one"), yield* account("other")];
  const has = yield* Deferred.make<void>();
  const goOn = yield* Deferred.make<void>();
  const held = yield* withTransaction(
    approves(one.of).pipe(
      Effect.tap(() => Deferred.succeed(has, undefined)),
      Effect.tap(() => Deferred.await(goOn)),
    ),
  ).pipe(Effect.forkChild);
  yield* Deferred.await(has);
  const free = yield* Effect.forkChild(apps.end(other.of));
  const ended = yield* Fiber.join(free).pipe(
    Effect.timeout("5 seconds"),
    // Else it would wait for the lock until the end of all.
    Effect.ensuring(Deferred.succeed(goOn, undefined)),
  );
  is(ended, true, "another account's Sign out");
  is(yield* Fiber.join(held), null, "an approval of the first account");
});

await Effect.runPromise(
  program.pipe(Effect.timeout("30 seconds"), Effect.provide(services), Effect.scoped),
);
console.log("signOutLock: Sign out and an approval wait for each other, whichever is first");
process.exit(0);

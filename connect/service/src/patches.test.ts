// What our patches add to the service, on T3's own test kit. The refusals as a client sees them are in
// round.ts, what is ordered is in inspect.ts.
import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Result from "effect/Result";

import * as ManagedEndpointProvider from "../src/environments/ManagedEndpointProvider.ts";
import {
  relayAccountDeletions,
  relayManagedEndpointAllocations,
  relayManagedTunnelLimits,
} from "../src/persistence/schema.ts";
import * as RelayRuntime from "../src/runtime.ts";
import * as Boundaries from "../testkit/story/Boundaries.ts";
import * as Story from "../testkit/story/Story.ts";

const origin = { localHttpHost: "127.0.0.1", localHttpPort: 3773 };
const machines = Array.from({ length: 8 }, (_, index) => ({
  userId: `user_${index}`,
  environmentId: `env-${index}`,
}));
type Machine = (typeof machines)[number];
type Endpoints = ManagedEndpointProvider.ManagedEndpointProvider["Service"];

const service = Effect.fn(function* (maximumTunnels?: number) {
  const context = yield* Boundaries.makeRelayTestContext({ config: { maximumTunnels } });
  return {
    tunnels: context.cloudflare.tunnels,
    make: (machine: Machine) =>
      Effect.result(
        context.run(
          Effect.flatMap(ManagedEndpointProvider.ManagedEndpointProvider, (endpoints) =>
            endpoints.provision({ ...machine, origin }),
          ),
        ),
      ),
    remove: (machine: Machine) =>
      context.run(
        Effect.flatMap(ManagedEndpointProvider.ManagedEndpointProvider, (endpoints) =>
          endpoints.deprovision(machine),
        ),
      ),
  };
});

describe("the limit for all accounts together", () => {
  it.effect("holds when many machines come at once, and gives a place back", () =>
    Effect.gen(function* () {
      const { tunnels, make, remove } = yield* service(4);
      const results = yield* Effect.forEach(machines, make, { concurrency: "unbounded" });
      const taken = machines.filter((_, index) => Result.isSuccess(results[index]!));
      const refused = machines.filter((_, index) => Result.isFailure(results[index]!));
      expect([taken.length, refused.length, tunnels.size]).toEqual([4, 4, 4]);
      for (const result of results.filter(Result.isFailure)) {
        expect(result.failure).toMatchObject({
          _tag: "ManagedTunnelLimitExceeded",
          ofAllAccounts: true,
          maxTunnels: 4,
          activeTunnels: 4,
        });
      }

      // A machine that has a tunnel is not a new one.
      expect(Result.isSuccess(yield* make(taken[0]!))).toBe(true);
      expect(Result.isFailure(yield* make(refused[0]!))).toBe(true);
      yield* remove(taken[1]!);
      expect(Result.isSuccess(yield* make(refused[0]!))).toBe(true);
      expect(Result.isFailure(yield* make(refused[1]!))).toBe(true);
      expect(Result.isFailure(yield* make(taken[1]!))).toBe(true);
    }),
  );

  it.effect("is not there when nobody sets it, as at T3", () =>
    Effect.gen(function* () {
      const { tunnels, make } = yield* service();
      const results = yield* Effect.forEach(machines, make);
      expect(results.every(Result.isSuccess)).toBe(true);
      expect(tunnels.size).toBe(machines.length);
    }),
  );
});

const atCloudflare = (tunnels: number, names: number) =>
  Story.expect(
    `Cloudflare has ${tunnels} tunnels and ${names} names`,
    ({ ctx: { cloudflare } }) => {
      const living = [...cloudflare.tunnels.values()].filter((tunnel) => tunnel.deletedAt === null);
      expect({ tunnels: living.length, names: cloudflare.dnsRecords.size }).toEqual({
        tunnels,
        names,
      });
    },
  );
const placesTaken = (places: number) =>
  Story.expect(`${places} places are taken`, ({ ctx }) =>
    Effect.gen(function* () {
      const rows = yield* Effect.promise(async () =>
        ctx.db.select().from(relayManagedEndpointAllocations),
      );
      expect(rows).toHaveLength(places);
    }),
  );
const tryLink = (user: Story.UserRef, host: Story.HostRef) => [
  Story.User.startLink(user),
  Story.ok(),
  Story.User.completeLink(user, host),
];
const refusedAsFull = Story.status(503, {
  code: "environment_link_unavailable",
  provisioningStage: "Talia Connect is full, all 6 places are taken. Please try again later",
});
const refusedAsTooMany = Story.status(403, {
  code: "environment_link_limit_exceeded",
  maxTunnels: 5,
});
const sweepLeftovers = Story.do("sweep what is left of unlinked machines", ({ ctx }) =>
  ctx.run(RelayRuntime.runRelayCronTunnelLeftovers).pipe(Effect.orDie),
);

/** A request in two steps: it begins, and waits for Cloudflare's answer to `op` until it ends. */
const held = (op: string, request: Story.StoryStep) => {
  const answered = Deferred.makeUnsafe<void>();
  let running: Fiber.Fiber<void, unknown> | undefined;
  return {
    begins: Story.do(`${request.summary}: it waits for ${op}`, (state) =>
      Effect.gen(function* () {
        const { cloudflare } = state.ctx;
        const before = cloudflare.onTunnelOp;
        const asked = yield* Deferred.make<void>();
        let done = false;
        cloudflare.onTunnelOp = (called, target) => {
          if (called !== op || done) return before?.(called, target);
          done = true;
          return Effect.andThen(Deferred.succeed(asked, undefined), Deferred.await(answered));
        };
        running = yield* Effect.forkChild(request.run(state));
        yield* Deferred.await(asked);
      }),
    ),
    ends: Story.do(`${request.summary}: it goes on`, () =>
      Effect.andThen(Deferred.succeed(answered, undefined), Fiber.join(running!)),
    ),
  };
};

describe("a place is taken as long as something of the machine is at Cloudflare", () => {
  const story = Story.make({
    name: "places",
    startTime: "2026-08-25T12:00:00.000Z",
    config: { maximumTunnels: 6 },
  });
  const alice = Story.User.ref("user_alice");
  const bob = Story.User.ref("user_bob");
  const a = Array.from({ length: 6 }, (_, index) => Story.Host.ref(`env-alice-${index}`));
  const b = Array.from({ length: 2 }, (_, index) => Story.Host.ref(`env-bob-${index}`));

  it.effect("so machines whose tunnels were cleaned up make no room, and come back", () =>
    story(
      a
        .slice(0, 5)
        .flatMap((host) => [
          ...Story.User.link(alice, host),
          Story.Host.registerRecovery(host),
          Story.ok(),
          Story.Cloudflare.setConnections(host, 0),
        ]),
      atCloudflare(5, 5),
      Story.advance("2 hours"),
      Story.reap({ deleted: 5 }),
      atCloudflare(0, 5),

      // The names are still there, so neither the account nor the service has a place more.
      tryLink(alice, a[5]!),
      refusedAsTooMany,
      Story.User.link(bob, b[0]!),
      tryLink(bob, b[1]!),
      refusedAsFull,
      atCloudflare(1, 6),
      placesTaken(6),

      // A full service and a full account take back who has a place, and count nobody twice.
      Story.Host.recoverTunnel(a[0]!),
      Story.ok(),
      Story.User.link(alice, a[1]!),
      atCloudflare(3, 6),
      placesTaken(6),
      tryLink(bob, b[1]!),
      refusedAsFull,

      Story.User.unlink(alice, a[2]!),
      Story.ok({ ok: true }),
      atCloudflare(3, 5),
      Story.User.link(bob, b[1]!),
      atCloudflare(4, 6),
    ),
  );

  it.effect("so unlinking a connected machine ends it at once, and frees its place", () =>
    story(
      a
        .slice(0, 5)
        .flatMap((host) => [
          ...Story.User.link(alice, host),
          Story.Cloudflare.setConnections(host, 4),
          Story.User.unlink(alice, host),
          Story.ok({ ok: true }),
          atCloudflare(0, 0),
          placesTaken(0),
        ]),
    ),
  );

  it.effect("so an unlink that Cloudflare refuses keeps the place until the sweep has it", () =>
    story(
      Story.Cloudflare.failTunnelOp("tunnel.disconnect"),
      a
        .slice(0, 5)
        .flatMap((host) => [
          ...Story.User.link(alice, host),
          Story.Cloudflare.setConnections(host, 4),
          Story.User.unlink(alice, host),
          Story.status(500),
        ]),
      tryLink(alice, a[5]!),
      refusedAsTooMany,
      Story.User.link(bob, b[0]!),
      tryLink(bob, b[1]!),
      refusedAsFull,
      placesTaken(6),

      Story.advance("16 minutes"),
      sweepLeftovers,
      placesTaken(6),
      Story.Cloudflare.clearFailures(),
      sweepLeftovers,
      // Bob's machine is linked and stays.
      atCloudflare(1, 1),
      placesTaken(1),
      Story.User.link(alice, a[5]!),
    ),
  );

  it.effect(
    "so an unlink while Cloudflare makes the tunnel leaves no tunnel that nobody knows of",
    () =>
      story(
        [...a.slice(0, 5).map((host) => [alice, host] as const), [bob, b[0]!] as const].flatMap(
          ([user, host]) => {
            const link = held("tunnel.create", Story.User.completeLink(user, host));
            return [
              ...[Story.User.startLink(user), Story.ok(), link.begins],
              ...[Story.User.unlink(user, host), Story.status(500)],
              ...[link.ends, Story.status(503)],
            ];
          },
        ),
        atCloudflare(6, 0),
        placesTaken(6),
        tryLink(alice, a[5]!),
        refusedAsTooMany,
        tryLink(bob, b[1]!),
        refusedAsFull,

        // The same machine may link again at once. It gets a tunnel of its own, not the one from before.
        Story.User.link(bob, b[0]!),
        atCloudflare(6, 1),
        Story.advance("14 minutes"),
        sweepLeftovers,
        placesTaken(6),
        Story.advance("2 minutes"),
        sweepLeftovers,
        atCloudflare(1, 1),
        placesTaken(1),
        Story.User.unlink(bob, b[0]!),
        Story.ok({ ok: true }),
        atCloudflare(0, 0),
        placesTaken(0),
      ),
  );

  // It has a tunnel written down, but that one is gone, and Cloudflare makes another.
  const comesBack = [
    ...Story.User.link(alice, a[0]!),
    Story.advance("1 second"),
    Story.Host.registerRecovery(a[0]!),
    Story.ok(),
    Story.advance("1 hour"),
    Story.User.releaseTunnel(alice, a[0]!),
    Story.ok({ ok: true }),
    atCloudflare(0, 1),
  ];
  const leavesNothing = [
    placesTaken(1),
    Story.advance("16 minutes"),
    sweepLeftovers,
    atCloudflare(0, 0),
    placesTaken(0),
  ];

  it.effect("so the same holds for a machine that comes back", () => {
    const recovery = held("tunnel.create", Story.Host.recoverTunnel(a[0]!));
    return story(
      comesBack,
      recovery.begins,
      Story.User.unlink(alice, a[0]!),
      Story.status(500),
      recovery.ends,
      Story.status(500),
      atCloudflare(1, 1),
      leavesNothing,
    );
  });

  it.effect(
    "so a removal that began first does not take the row of a tunnel that is being made",
    () => {
      const machine = { userId: alice.userId, environmentId: a[0]!.id };
      const use = (
        label: string,
        request: (endpoints: Endpoints) => Effect.Effect<unknown, unknown>,
      ) =>
        Story.do(label, ({ ctx }) =>
          ctx
            .run(Effect.flatMap(ManagedEndpointProvider.ManagedEndpointProvider, request))
            .pipe(Effect.asVoid),
        );
      const removal = held(
        "tunnel.list",
        use("removal", (endpoints) => endpoints.deprovision(machine)),
      );
      const tunnel = held(
        "tunnel.create",
        use("new tunnel", (endpoints) => endpoints.provision({ ...machine, origin })),
      );
      return story(
        comesBack,
        ...[removal.begins, tunnel.begins, removal.ends, tunnel.ends],
        atCloudflare(1, 1),
        placesTaken(1),
      );
    },
  );

  it.effect("but a link that Cloudflare refused is tried again at once", () =>
    story(
      Story.Cloudflare.failTunnelOp("tunnel.create", { once: true }),
      tryLink(alice, a[0]!),
      Story.status(503),
      atCloudflare(0, 0),
      placesTaken(1),
      Story.User.link(alice, a[0]!),
      atCloudflare(1, 1),
      placesTaken(1),
    ),
  );

  it.effect("but a machine that was just linked and went off is unlinked at once", () =>
    story(
      Story.User.link(alice, a[0]!),
      Story.advance("1 second"),
      Story.Host.registerRecovery(a[0]!),
      Story.ok(),
      Story.advance("1 second"),
      Story.User.releaseTunnel(alice, a[0]!),
      Story.ok({ ok: true }),
      Story.User.unlink(alice, a[0]!),
      Story.ok({ ok: true }),
      atCloudflare(0, 0),
      placesTaken(0),
    ),
  );

  it.effect("also when the service ended before it wrote down what it had made", () =>
    story(
      Story.User.link(alice, a[0]!),
      Story.do("forget the ids", ({ ctx }) =>
        Effect.promise(async () =>
          ctx.db.update(relayManagedEndpointAllocations).set({ tunnelId: null, dnsRecordId: null }),
        ),
      ),
      Story.User.unlink(alice, a[0]!),
      Story.ok({ ok: true }),
      atCloudflare(0, 0),
      placesTaken(0),
    ),
  );
});

describe("the sign-in of the desktop app", () => {
  const alice = Story.User.ref("user_alice");
  const bob = Story.User.ref("user_bob");
  const host = Story.Host.ref("env-alice");
  /** The page's step of T3's kit, with an OAuth token of this application in place of the session. */
  const exchangeOf = (clientId: string) => [
    Story.do(`${clientId} has signed in`, (state) =>
      Effect.sync(() => {
        const { userId, sessionToken } = state.ensureUser(alice);
        const { sessionTokens, oauthTokens } = state.ctx.identity;
        sessionTokens.delete(sessionToken);
        oauthTokens.set(sessionToken, { sub: userId, clientId } as { readonly sub: string });
      }),
    ),
    Story.User.exchangeDpop(alice),
  ];
  const refused = Story.status(401, { code: "auth_invalid", reason: "invalid_bearer" });
  const cliOAuthClientId = "command-line";

  it.effect("opens the account, and nobody else's OAuth sign-in does", () =>
    Story.make({ name: "app", config: { cliOAuthClientId, appOAuthClientId: "app" } })(
      ...[exchangeOf("app"), Story.ok()],
      ...[exchangeOf(cliOAuthClientId), refused],
      ...[exchangeOf("another"), refused],
    ),
  );
  it.effect("opens nothing where the setting is missing, as at T3", () =>
    Story.make({ name: "no app", config: { cliOAuthClientId } })(
      ...[Story.User.exchangeDpop(alice), Story.ok()],
      ...[exchangeOf("app"), refused],
      ...[exchangeOf(cliOAuthClientId), refused],
    ),
  );

  it.effect("opens nothing when both applications are the same one", () =>
    Story.make({ name: "one", config: { cliOAuthClientId, appOAuthClientId: cliOAuthClientId } })(
      ...[exchangeOf(cliOAuthClientId), refused],
    ),
  );

  // Clerk is not asked about a signed token, so one of a deleted account is taken for up to a day.
  const deletion = (appOAuthClientId: string | undefined) =>
    Story.make({
      name: "deletion",
      startTime: "2026-08-25T12:00:00.000Z",
      config: { appOAuthClientId },
    });
  const deleteAccount = (userId: string) =>
    Story.Webhook.clerk({ type: "user.deleted", data: { id: userId } });
  const sweep = Story.do("sweep the deleted accounts", ({ ctx }) =>
    ctx.run(RelayRuntime.runRelayCronAccountDeletions).pipe(Effect.orDie),
  );
  const deletions = (done: number, open: number) =>
    Story.expect(`${done} deletions are done and ${open} are not`, ({ ctx }) =>
      Effect.gen(function* () {
        const rows = yield* Effect.promise(async () => ctx.db.select().from(relayAccountDeletions));
        const isOpen = rows.filter((row) => row.completedAt === null).length;
        expect({ done: rows.length - isOpen, open: isOpen }).toEqual({ done, open });
      }),
    );

  it.effect("does not outlive the clean-up of a deleted account", () =>
    deletion("app")(
      Story.User.link(alice, host),
      Story.User.link(bob, Story.Host.ref("env-bob")),
      deleteAccount(alice.userId),
      Story.advance("1 hour"),
      ...[sweep, placesTaken(1), deletions(1, 0)],
      Story.advance("22 hours"),
      Story.User.link(alice, host),
      ...[sweep, placesTaken(1), atCloudflare(1, 1), deletions(1, 0)],
      // Again, and while Cloudflare refuses: it stays open until all is gone.
      Story.User.link(alice, host),
      Story.Cloudflare.failTunnelOp("tunnel.delete"),
      ...[sweep, placesTaken(2), deletions(0, 1)],
      Story.Cloudflare.clearFailures(),
      ...[sweep, placesTaken(1), atCloudflare(1, 1), deletions(1, 0)],
    ),
  );
  it.effect("does not hold up the clean-up when many accounts are deleted", () =>
    deletion("app")(
      Array.from({ length: 30 }, (_, index) => deleteAccount(`user_gone_${index}`)),
      Story.advance("1 hour"),
      // One sweep looks at 25 of them.
      ...[sweep, deletions(25, 5)],
      Story.User.link(alice, host),
      deleteAccount(alice.userId),
      ...[sweep, placesTaken(0), deletions(30, 1)],
    ),
  );
  it.effect("changes nothing in that clean-up where the setting is missing", () =>
    deletion(undefined)(
      Story.User.link(alice, host),
      deleteAccount(alice.userId),
      Story.advance("1 hour"),
      ...[sweep, placesTaken(0), deletions(1, 0)],
      Story.User.link(alice, host),
      ...[sweep, placesTaken(1), deletions(1, 0)],
    ),
  );
});

describe("the number of machines that an account may have", () => {
  const alice = Story.User.ref("user_alice");
  const says = (more: object) => [
    Story.User.getT3ChatLink(alice),
    Story.response("the whole answer", (answer) => {
      expect(answer).toMatchObject({ status: 200 });
      expect(answer.body).toEqual({ available: false, link: null, ...more });
    }),
  ];
  const story = Story.make({ name: "number", config: { t3Chat: undefined } });

  it.effect("is always said, and an account's own number goes first", () =>
    story(
      Story.User.exists(alice),
      says({ maxTunnelsOverride: 5 }),
      Story.do("alice gets 2", ({ ctx }) =>
        Effect.promise(async () => {
          const at = "2026-08-25T12:00:00.000Z";
          const own = { userId: alice.userId, maxTunnels: 2, createdAt: at, updatedAt: at };
          await ctx.db.insert(relayManagedTunnelLimits).values(own);
        }),
      ),
      says({ maxTunnelsOverride: 2 }),
    ),
  );
});

describe("a name that public DNS lost", () => {
  const story = Story.make({ name: "lost name", startTime: "2026-08-25T12:00:00.000Z" });
  const alice = Story.User.ref("user_alice");
  const host = Story.Host.ref("env-alice");
  const loseTheName = Story.do("Cloudflare loses the name", ({ ctx }) =>
    Effect.sync(() => ctx.cloudflare.dnsRecords.clear()),
  );

  it.effect("is made again when the machine says so, and not when it only asks for its tunnel", () =>
    story(
      Story.User.link(alice, host),
      atCloudflare(1, 1),
      loseTheName,
      Story.Host.recoverTunnel(host),
      Story.ok(),
      atCloudflare(1, 0),
      Story.Host.recoverTunnel(host, { dnsMissing: true }),
      Story.ok(),
      atCloudflare(1, 1),
    ),
  );
});

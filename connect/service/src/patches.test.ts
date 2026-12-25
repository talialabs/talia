// What our patches add to the service, on T3's own test kit. The refusals as a client sees them are in
// round.ts, what is ordered is in inspect.ts.
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";

import * as ManagedEndpointProvider from "../src/environments/ManagedEndpointProvider.ts";
import { relayManagedEndpointAllocations } from "../src/persistence/schema.ts";
import * as RelayRuntime from "../src/runtime.ts";
import * as Boundaries from "../testkit/story/Boundaries.ts";
import * as Story from "../testkit/story/Story.ts";

const origin = { localHttpHost: "127.0.0.1", localHttpPort: 3773 };
const machines = Array.from({ length: 8 }, (_, index) => ({
  userId: `user_${index}`,
  environmentId: `env-${index}`,
}));
type Machine = (typeof machines)[number];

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
  provisioningStage: "Talia Connect is full, all 4 places are taken. Please try again later",
});
const refusedAsTooMany = Story.status(403, {
  code: "environment_link_limit_exceeded",
  maxTunnels: 3,
});
const sweepLeftovers = Story.do("sweep what is left of unlinked machines", ({ ctx }) =>
  ctx.run(RelayRuntime.runRelayCronTunnelLeftovers).pipe(Effect.orDie),
);

describe("a place is taken as long as something of the machine is at Cloudflare", () => {
  const story = Story.make({
    name: "places",
    startTime: "2026-08-25T12:00:00.000Z",
    config: { maximumTunnels: 4 },
  });
  const alice = Story.User.ref("user_alice");
  const bob = Story.User.ref("user_bob");
  const a = Array.from({ length: 5 }, (_, index) => Story.Host.ref(`env-alice-${index}`));
  const b = Array.from({ length: 2 }, (_, index) => Story.Host.ref(`env-bob-${index}`));

  it.effect("so machines whose tunnels were cleaned up make no room, and come back", () =>
    story(
      a
        .slice(0, 3)
        .flatMap((host) => [
          ...Story.User.link(alice, host),
          Story.Host.registerRecovery(host),
          Story.ok(),
          Story.Cloudflare.setConnections(host, 0),
        ]),
      atCloudflare(3, 3),
      Story.advance("2 hours"),
      Story.reap({ deleted: 3 }),
      atCloudflare(0, 3),

      // The names are still there, so neither the account nor the service has a place more.
      tryLink(alice, a[3]!),
      refusedAsTooMany,
      Story.User.link(bob, b[0]!),
      tryLink(bob, b[1]!),
      refusedAsFull,
      atCloudflare(1, 4),
      placesTaken(4),

      // A full service and a full account take back who has a place, and count nobody twice.
      Story.Host.recoverTunnel(a[0]!),
      Story.ok(),
      Story.User.link(alice, a[1]!),
      atCloudflare(3, 4),
      placesTaken(4),
      tryLink(bob, b[1]!),
      refusedAsFull,

      Story.User.unlink(alice, a[2]!),
      Story.ok({ ok: true }),
      atCloudflare(3, 3),
      Story.User.link(bob, b[1]!),
      atCloudflare(4, 4),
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
        .slice(0, 3)
        .flatMap((host) => [
          ...Story.User.link(alice, host),
          Story.Cloudflare.setConnections(host, 4),
          Story.User.unlink(alice, host),
          Story.status(500),
        ]),
      tryLink(alice, a[3]!),
      refusedAsTooMany,
      Story.User.link(bob, b[0]!),
      tryLink(bob, b[1]!),
      refusedAsFull,
      placesTaken(4),

      Story.advance("16 minutes"),
      sweepLeftovers,
      placesTaken(4),
      Story.Cloudflare.clearFailures(),
      sweepLeftovers,
      // Bob's machine is linked and stays.
      atCloudflare(1, 1),
      placesTaken(1),
      Story.User.link(alice, a[3]!),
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

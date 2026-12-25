// What our patches add to the service, on T3's own test kit. The refusals as a client sees them are in
// round.ts, what is ordered is in inspect.ts.
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";

import * as ManagedEndpointProvider from "../src/environments/ManagedEndpointProvider.ts";
import * as Boundaries from "../testkit/story/Boundaries.ts";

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

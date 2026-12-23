// Writes expected/pull_routing.json: which machine the web app sends a pull request call to, run from
// the web app's own router (`createPullRequestRouter`) with its own permission rules, on machines that
// are made up here. Every call it makes is recorded with the answer it was given, so that the test
// gives the same answers. Needs `. scripts/upstream-env.sh`, then `node pull_routing.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withPackages } from "./web.mjs";

const REF = { projectId: "p1", repository: "Acme/Widgets", number: 7 };

const DESK = "https://desk.example.net";
const REEF = "https://reef.example.net";
const PEAK = "https://peak.example.net";

/** A machine of a story: its permission, and the account its code host is signed in with. */
const machine = (id, url, permission = "off", rest = {}) => ({
  id,
  url,
  permission,
  connected: true,
  account: "acct-1",
  checks: true,
  ...rest,
});
const desk = (permission = "read-write", url = DESK, rest = {}) => machine("desk", url, permission, rest);
const reef = (permission = "read-write", url = REEF, rest = {}) => machine("reef", url, permission, rest);
const peak = (permission = "read-write", url = PEAK, rest = {}) => machine("peak", url, permission, rest);

const call = (method, input = REF, rest = {}) => ({ method: `pullRequests.${method}`, input, ...rest });
const comment = (rest) => call("comment", { ...REF, body: "Looks right." }, rest);
const refused = (operation) => ({
  fail: { _tag: "PullRequestOperationError", operation, detail: "It said no." },
});
const gone = { fail: { _tag: "EnvironmentRpcUnavailableError" } };

const stories = [
  {
    name: "one machine: nothing is routed",
    machines: [desk()],
    steps: [call("detail"), comment()],
  },
  {
    name: "sharing off: every call goes where it went",
    machines: [desk("off"), reef("off")],
    steps: [call("detail"), comment()],
  },
  {
    name: "a read goes to the other machine and comes back as the origin's",
    machines: [desk("read"), reef("read")],
    steps: [call("detail"), call("activity"), call("summary")],
  },
  {
    name: "reading needs both sides to allow it",
    machines: [desk("off"), reef("read-write")],
    steps: [call("detail"), call("activity")],
  },
  {
    name: "a machine on this computer is asked first, then the others, then the origin",
    machines: [desk(), reef(), peak("read-write", "http://localhost:4100")],
    answers: {
      peak: { "pullRequests.activity": [refused("activity")] },
      reef: { "pullRequests.activity": [refused("activity")] },
    },
    steps: [call("activity")],
  },
  {
    name: "an origin on this computer answers its own read",
    machines: [desk("read", "http://127.0.0.1:3773"), reef("read")],
    answers: { desk: { "pullRequests.activity": [{ ok: { from: "desk" } }, refused("activity")] } },
    steps: [call("activity"), call("activity")],
  },
  {
    name: "writing needs read and act on the origin",
    machines: [desk("read"), reef("read-write", "http://localhost:4100")],
    steps: [comment()],
  },
  {
    name: "writing needs read and act on the other machine",
    machines: [desk("read-write"), reef("read", "http://localhost:4100")],
    steps: [comment()],
  },
  {
    name: "a write of a distant origin goes to it before another distant machine",
    machines: [desk(), reef()],
    steps: [comment()],
  },
  {
    name: "a write goes to the machine on this computer first",
    machines: [desk(), reef("read-write", "http://[::1]:4100")],
    steps: [comment(), call("runAction", { ...REF, action: "close" })],
  },
  {
    name: "a write of an origin on this computer goes to it first",
    machines: [desk("read-write", "http://127.0.0.1:3773"), reef("read-write", "http://localhost:4100")],
    steps: [comment()],
  },
  {
    name: "another account on the other machine: not used",
    machines: [desk(), reef("read-write", "http://localhost:4100", { account: "acct-2" })],
    steps: [call("activity"), comment()],
  },
  {
    name: "another provider on the other machine: not used",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: {
      reef: {
        "pullRequests.routingIdentity": [
          { ok: { accountId: "acct-1", host: "github.com", provider: "gitlab", viewer: "me" } },
        ],
      },
    },
    steps: [call("activity")],
  },
  {
    name: "another host on the other machine: not used",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: {
      reef: {
        "pullRequests.routingIdentity": [
          { ok: { accountId: "acct-1", host: "ghe.example.net", provider: "github", viewer: "me" } },
        ],
      },
    },
    steps: [comment()],
  },
  {
    name: "an origin that cannot say its account keeps the call as it was",
    machines: [desk(), reef()],
    answers: { desk: { "pullRequests.routing": [refused("routing")] } },
    steps: [comment(), call("activity")],
  },
  {
    name: "an origin whose account does not come in time keeps the call as it was",
    machines: [desk(), reef()],
    answers: { desk: { "pullRequests.routing": ["hang"] } },
    steps: [comment()],
  },
  {
    name: "another machine that cannot say its account is passed over",
    machines: [desk(), reef(), peak()],
    answers: {
      reef: { "pullRequests.routingIdentity": [refused("routingIdentity"), "hang"] },
    },
    steps: [call("activity"), call("filesViewed")],
  },
  {
    name: "a write refused before it was sent goes to the next",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: { reef: { "pullRequests.comment": [refused("routeIdentity"), gone] } },
    steps: [comment(), comment()],
  },
  {
    name: "a write that failed otherwise is not sent again",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: { reef: { "pullRequests.comment": [refused("comment")] } },
    steps: [comment()],
  },
  {
    name: "a write whose last machine refused it says so",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: {
      desk: { "pullRequests.comment": [refused("routeIdentity")] },
      reef: { "pullRequests.comment": [refused("routeIdentity")] },
    },
    steps: [comment()],
  },
  {
    name: "a read that does not come in time goes to the next",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: { reef: { "pullRequests.activity": ["hang"] } },
    steps: [call("activity")],
  },
  {
    name: "turned off: the very next call no longer goes there",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    steps: [comment(), comment({ set: { reef: "off" } }), comment({ set: { reef: "read-write" } })],
  },
  {
    name: "turned off while the accounts are asked",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: {
      desk: {
        "pullRequests.routing": [
          {
            ok: {
              accountId: "acct-1",
              host: "github.com",
              provider: "github",
              viewer: "me",
              projectTitle: "Widgets",
              workspaceRoot: "/w/desk",
            },
            then: { permission: { reef: "off" } },
          },
        ],
      },
    },
    steps: [comment()],
  },
  {
    name: "turned off while the other machine says its account",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: {
      reef: {
        "pullRequests.routingIdentity": [
          {
            ok: { accountId: "acct-1", host: "github.com", provider: "github", viewer: "me" },
            then: { permission: { desk: "off" } },
          },
        ],
      },
    },
    steps: [comment()],
  },
  {
    name: "a machine whose address changed is no longer trusted",
    machines: [desk(), reef("read-write", REEF, { movedFrom: "https://old.example.net" })],
    steps: [call("activity"), comment()],
  },
  {
    name: "a machine that is not connected is left out",
    machines: [desk(), reef("read-write", "http://localhost:4100", { connected: false })],
    steps: [call("activity"), comment()],
  },
  {
    name: "a provider that cannot be shared is asked once",
    machines: [desk(), reef()],
    answers: {
      desk: {
        "pullRequests.routing": [
          { fail: { _tag: "PullRequestUnavailableError", reason: "provider-unsupported" } },
        ],
      },
    },
    steps: [call("activity"), call("activity"), comment()],
  },
  {
    name: "checks go only to a machine that says it has them",
    machines: [desk(), reef("read-write", "http://localhost:4100", { checks: false }), peak()],
    steps: [call("checks")],
  },
  {
    name: "review guides and lists are not shared",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    steps: [call("reviewGuide"), call("list", { state: "open" }), call("diff")],
  },
  {
    name: "after a write, the machines that read it forget it",
    machines: [desk("read-write", DESK), reef("read-write", "http://localhost:4100"), peak("read")],
    steps: [call("activity"), comment(), call("setLabels", { ...REF, labels: ["bug"] })],
  },
  {
    name: "after files are marked seen, they are forgotten even when it failed",
    machines: [desk(), reef("read-write", "http://localhost:4100")],
    answers: { reef: { "pullRequests.setFilesViewed": [{ ok: null }, refused("setFilesViewed")] } },
    steps: [
      call("filesViewed"),
      call("setFilesViewed", { ...REF, paths: ["a.ts"], viewed: true }),
      call("setFilesViewed", { ...REF, paths: ["a.ts"], viewed: false }),
    ],
  },
  {
    name: "a refresh of the person reaches the machines that answered",
    machines: [desk("read"), reef("read")],
    steps: [
      call("activity"),
      call("invalidate", { reference: REF }),
      call("invalidate", {}),
      call("invalidate", { reference: { ...REF, number: 9 } }),
    ],
  },
  {
    name: "a refresh after sharing is turned off stays with the origin",
    machines: [desk("read"), reef("read")],
    steps: [call("activity"), call("invalidate", { reference: REF }, { set: { reef: "off" } })],
  },
  {
    name: "when nobody answers afresh, the origin's own answer is shown",
    machines: [desk("read"), reef("read")],
    answers: {
      desk: { "pullRequests.detail": [refused("detail"), { ok: { from: "desk-old" } }] },
      reef: { "pullRequests.detail": [refused("detail")] },
    },
    steps: [call("detail")],
  },
  {
    name: "a read that must be new fails instead",
    machines: [desk("read"), reef("read")],
    answers: {
      desk: { "pullRequests.summary": [refused("summary")] },
      reef: { "pullRequests.summary": [refused("summary")] },
    },
    steps: [call("summary", { ...REF, allowStale: false })],
  },
];

// Run beside the web app's `packages`: its router, its permission rules and its contracts, with a
// registry and sessions made up here.
const PROGRAM = `
import * as Contracts from "@t3tools/contracts";
import { initializeGT } from "gt-i18n";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";
import { EnvironmentRegistry, EnvironmentNotRegisteredError } from "./src/connection/registry.ts";
import { EnvironmentSupervisor } from "./src/connection/supervisor.ts";
import { PrimaryConnectionTarget } from "./src/connection/model.ts";
import {
  PullRequestRoutingPermissions,
  makePullRequestRoutingPermissions,
} from "./src/connection/pullRequestRoutingPermissions.ts";
import { EnvironmentRpcUnavailableError, RpcPermissionGuard } from "./src/rpc/client.ts";
import { createPullRequestRouter } from "./src/state/pullRequestRouting.ts";

// The router words its own refusals, as the app does: in English here.
initializeGT({ defaultLocale: "en-US" });

// What the wire carries of an input: the schema of the call drops what it does not know.
const carried = {
  "pullRequests.routing": Contracts.PullRequestRef,
  "pullRequests.invalidate": Contracts.PullRequestInvalidateInput,
  "pullRequests.reportState": Contracts.PullRequestReportStateInput,
};
const wire = (method, input) => {
  const schema = carried[method];
  return JSON.parse(JSON.stringify(schema ? Schema.encodeUnknownSync(schema)(input) : input));
};

const usual = (machine, method) => {
  const env = machine.id;
  const account = {
    accountId: machine.account, host: "github.com", provider: "github", viewer: "me",
  };
  switch (method.slice("pullRequests.".length)) {
    case "routing":
      return { ...account, host: "GitHub.com", projectTitle: "Widgets", workspaceRoot: "/w/" + env };
    case "routingIdentity":
      return account;
    case "detail":
      return {
        projectId: "project-" + env, projectTitle: "at " + env, workspaceRoot: "/w/" + env,
        state: "open", isDraft: false, from: env,
      };
    case "summary":
      return { projectId: "project-" + env, state: "merged", from: env };
    case "runAction":
      return { projectId: "project-" + env, state: "closed", from: env };
    case "invalidate":
    case "reportState":
      return null;
    case "activity":
    case "comment":
    case "diff":
    case "list":
      return { from: env };
    default:
      return { projectId: "project-" + env, from: env };
  }
};

const failure = (fields) => {
  if (fields._tag === "PullRequestUnavailableError")
    return new Contracts.PullRequestUnavailableError({ reason: fields.reason, provider: "github" });
  if (fields._tag === "EnvironmentRpcUnavailableError")
    return new EnvironmentRpcUnavailableError({ environmentId: "x", message: "Not connected." });
  return fields;
};
const told = (error) => {
  const out = {};
  for (const name of ["_tag", "operation", "reason", "detail"])
    if (error[name] !== undefined) out[name] = error[name];
  return out;
};

const entryOf = (machine, url = machine.url) => ({
  target: new PrimaryConnectionTarget({
    environmentId: machine.id,
    label: machine.id,
    httpBaseUrl: url,
    wsBaseUrl: url.replace("http", "ws"),
  }),
  profile: Option.none(),
  enabled: true,
});

export const run = (story) => {
  const machines = new Map(story.machines.map((machine) => [machine.id, { ...machine }]));
  const queues = structuredClone(story.answers ?? {});
  let made = [];
  let stored = [];

  const program = Effect.gen(function* () {
    const permissions = yield* makePullRequestRoutingPermissions({
      read: Effect.succeed([]),
      write: (next) => Effect.sync(() => { stored = next; }),
    });
    const allow = (changes) =>
      Effect.forEach(Object.entries(changes), ([id, permission]) => {
        machines.get(id).permission = permission;
        return permissions.set(entryOf(machines.get(id)), permission);
      }, { discard: true });
    for (const machine of machines.values())
      yield* permissions.set(entryOf(machine, machine.movedFrom ?? machine.url), machine.permission);

    const answer = (machine, method, input) =>
      Effect.suspend(() => {
        const queue = queues[machine.id]?.[method];
        const said = queue === undefined ? undefined : queue.length > 1 ? queue.shift() : queue[0];
        const record = { machine: machine.id, method, input: wire(method, input) };
        made.push(record);
        if (said === "hang") {
          record.hang = true;
          return Effect.never;
        }
        const then = said?.then?.permission ? allow(said.then.permission) : Effect.void;
        if (said?.then) record.then = said.then;
        if (said?.fail) {
          record.fail = said.fail;
          return then.pipe(Effect.andThen(Effect.fail(failure(said.fail))));
        }
        record.ok = said && "ok" in said ? said.ok : usual(machine, method);
        return then.pipe(Effect.andThen(Effect.succeed(record.ok)));
      });

    const supervisors = new Map();
    for (const machine of machines.values()) {
      const client = new Proxy({}, { get: (_, method) => (input) => answer(machine, method, input) });
      const session = {
        client,
        initialConfig: Effect.succeed({
          environment: { capabilities: { pullRequestChecks: machine.checks } },
        }),
      };
      supervisors.set(machine.id, {
        target: entryOf(machine).target,
        session: yield* SubscriptionRef.make(
          machine.connected ? Option.some(session) : Option.none(),
        ),
      });
    }
    const registry = {
      entries: yield* SubscriptionRef.make(
        new Map([...machines.values()].map((machine) => [machine.id, entryOf(machine)])),
      ),
      run: (id, effect) => {
        const supervisor = supervisors.get(id);
        return supervisor === undefined
          ? Effect.fail(new EnvironmentNotRegisteredError({ environmentId: id, message: "gone" }))
          : effect.pipe(Effect.provideService(EnvironmentSupervisor, supervisor));
      },
    };

    const route = createPullRequestRouter();
    const steps = [];
    for (const step of story.steps) {
      if (step.set) yield* allow(step.set);
      made = [];
      const origin = step.origin ?? "desk";
      const fiber = yield* route(step.method, step.input).pipe(
        Effect.provideService(EnvironmentSupervisor, supervisors.get(origin)),
        Effect.provideService(EnvironmentRegistry, registry),
        Effect.provideService(PullRequestRoutingPermissions, permissions),
        Effect.provideService(RpcPermissionGuard, { authorize: () => Effect.void }),
        Effect.forkChild,
      );
      // Time passes until the call is over: a second at a time, so that each limit is met.
      for (let second = 0; second < 300 && fiber.pollUnsafe() === undefined; second++) {
        yield* TestClock.adjust("1 second");
        yield* Effect.yieldNow;
      }
      const exit = fiber.pollUnsafe();
      if (exit === undefined) throw new Error("the call did not end: " + story.name);
      // What is sent without being waited for.
      yield* TestClock.adjust("10 seconds");
      const result = Exit.isSuccess(exit)
        ? { ok: exit.value ?? null }
        : { fail: told(Cause.squash(exit.cause)) };
      steps.push({
        origin, method: step.method, input: step.input,
        ...(step.set ? { set: step.set } : {}), calls: made, result,
      });
    }
    return {
      name: story.name,
      machines: story.machines,
      steps,
    };
  });

  return Effect.runPromise(program.pipe(Effect.provide(TestClock.layer()), Effect.scoped));
};
`;

await withPackages(async (dir) => {
  const program = join(dir, "packages/client-runtime/program.mjs");
  writeFileSync(program, PROGRAM);
  const { run } = await import(program);
  const answers = [];
  for (const story of stories) answers.push(await run(story));
  writeFileSync(
    new URL("expected/pull_routing.json", import.meta.url),
    `${JSON.stringify(answers, null, 1)}\n`,
  );
  for (const story of answers) {
    console.log(story.name);
    for (const step of story.steps) {
      const sent = step.calls.map((one) => `${one.machine}:${one.method.slice(13)}`);
      console.log(" ", step.method.slice(13), "->", sent.join(" "), step.result.fail ? "FAILED" : "");
    }
  }
});

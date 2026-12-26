// Runs upstream's ThreadSettlementService over upstream's projection store, with
// made-up git, terminals and pull requests, and records what it reads, looks up
// and dispatches. Also writes down the SQL of the queries it reads threads with,
// which the crate runs as it stands.
//
//   . scripts/upstream-env.sh
//   node crates/talia-settlement/tests/upstream/make-fixtures.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import {
  Contracts,
  DateTime,
  Effect,
  Layer,
  load,
  Option,
  Queue,
  run,
  SqlClient,
  Statement,
  Stream,
  TestClock,
} from "./lib.mjs";

const home = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-settlement-fixtures-"));
process.env.HOME = home;
const { NOW, worlds } = await import("./worlds.mjs");

const platform = "node_modules/@effect/platform-node/dist";
const NodeCrypto = await load(`${platform}/NodeCrypto.js`);
const NodeFileSystem = await load(`${platform}/NodeFileSystem.js`);
const NodePathLayer = await load(`${platform}/NodePath.js`);
const Fixtures = await load("testkit/PersistenceFixtures.ts");
const ProjectionStore = await load("src/orchestration-v2/ProjectionStore.ts");
const EventSink = await load("src/orchestration-v2/EventSink.ts");
const Service = await load("src/orchestration-v2/ThreadSettlementService.ts");
const Orchestrator = await load("src/orchestration-v2/Orchestrator.ts");
const ProjectStore = await load("src/orchestration-v2/ProjectStore.ts");
const Pending = await load("src/orchestration-v2/PendingSettleScripts.ts");
const ServerSettings = await load("src/serverSettings.ts");
const GitManager = await load("src/git/GitManager.ts");
const PullRequestService = await load("src/pullRequest/PullRequestService.ts");
const Identity = await load("src/project/RepositoryIdentityResolver.ts");
const Terminals = await load("src/terminal/Manager.ts");
const Setup = await load("src/project/ProjectSetupScriptRunner.ts");

const { isChangeRequestCloseCommand } = await load(
  "src/sourceControl/sourceControlDefinitions.ts",
);

// Commands a turn may run, to see which of them close a pull request.
const COMMANDS = [
  "gh pr merge 12 --squash",
  "cd app && gh pr close 12",
  "gh stack merge",
  "gh pr view 12",
  "gh pr checkout 12",
  "ghpr merge",
  "enough pr merge",
  "gh  pr\tmerge",
  "gh pr merged",
  "glab mr accept 3",
  "glab mr merge",
  "glab mr list",
  "tea pr m 4",
  "tea pulls close 4",
  "fj pr merge 4",
  "gt pr close 4",
  "src pr merge",
  "az repos pr update --id 5 --status completed",
  "az repos pr update --id 5 --status=\"abandoned\"",
  "az repos pr update --id 5 --status active",
  "az repos pr update --id 5; echo --status completed",
  "origin pr merge 7",
  "cafe stack close",
  "echo gh pr merge",
  "git merge main",
];

const crate = NodePath.join(import.meta.dirname, "../..");
const fixtureDirectory = NodePath.join(crate, "tests/fixtures");
const sqlDirectory = NodePath.join(crate, "src/sql");

// The tables the two queries read.
const TABLES = [
  "orchestration_v2_projection_threads",
  "orchestration_v2_projection_runs",
  "orchestration_v2_projection_subagents",
  "orchestration_v2_projection_turn_items",
  "orchestration_v2_projection_runtime_requests",
  "orchestration_v2_projection_messages",
  "orchestration_v2_projection_provider_threads",
];

const dump = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const tables = [];
  for (const table of TABLES) {
    const info = yield* sql.unsafe(`PRAGMA table_info(${table})`);
    const columns = info.map((column) => column.name);
    const rows = yield* sql.unsafe(`SELECT ${columns.join(", ")} FROM ${table} ORDER BY rowid`);
    tables.push({ table, columns, rows: rows.map((row) => columns.map((column) => row[column])) });
  }
  return tables;
});

/** Upstream's records with every time in milliseconds. */
const plain = (value) => {
  if (value === null || typeof value !== "object") return value;
  if (DateTime.isDateTime(value)) return DateTime.toEpochMillis(value);
  if (Array.isArray(value)) return value.map(plain);
  return Object.fromEntries(
    Object.entries(value)
      .filter(([, field]) => field !== undefined)
      .map(([key, field]) => [key, plain(field)]),
  );
};

const statements = [];
const captured = (effect) =>
  effect.pipe(
    Effect.provideService(Statement.CurrentTransformer, (statement) =>
      Effect.sync(() => {
        const [text, parameters] = statement.compile();
        statements.push({ text, parameters });
        return statement;
      }),
    ),
  );

/** The fields the crate reads of a candidate. */
const candidate = (thread) =>
  plain({
    id: thread.id,
    createdAt: thread.createdAt,
    updatedAt: thread.updatedAt,
    projectId: thread.projectId,
    branch: thread.branch,
    worktreePath: thread.worktreePath,
    archivedAt: thread.archivedAt,
    settledOverride: thread.settledOverride,
    pinnedAt: thread.pinnedAt ?? null,
    autoSettleDisabledAt: thread.autoSettleDisabledAt ?? null,
    snoozedUntil: thread.snoozedUntil ?? null,
    snoozedAt: thread.snoozedAt ?? null,
    lastSnoozeWakeAt: thread.lastSnoozeWakeAt ?? null,
    delegated: Contracts.isDelegatedAppThread(thread),
    latestRunId: thread.latestRunId,
    status: thread.status,
    latestRunRequestedAt: thread.latestRunRequestedAt,
    latestRunStartedAt: thread.latestRunStartedAt,
    latestRunCompletedAt: thread.latestRunCompletedAt,
    latestUserMessageAt: thread.latestUserMessageAt,
    latestResumingMessageAt: thread.latestResumingMessageAt ?? null,
    latestRunQuiet: thread.latestRunQuiet ?? false,
    pendingGuestMessageCount: thread.pendingGuestMessageCount ?? 0,
    pendingBackgroundTasks: thread.pendingBackgroundTasks ?? [],
  });

const byText = (a, b) => (JSON.stringify(a) < JSON.stringify(b) ? -1 : 1);

const record = (world) => {
  const dispatched = [];
  const lookups = [];
  const layers = Fixtures.makePersistenceLayers();
  return Effect.gen(function* () {
    yield* TestClock.setTime(NOW);
    const sink = yield* EventSink.EventSinkV2;
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const events = yield* Queue.unbounded();
    const merges = yield* Queue.unbounded();
    const refreshes = yield* Queue.unbounded();
    for (const event of world.events) yield* sink.write({ events: [event] });
    const tables = yield* dump;

    const candidates = (yield* captured(store.getSettlementCandidates())).map(candidate);
    const all = statements.splice(0);
    const some = world.events[0].threadId;
    yield* captured(store.getSettlementCandidates(some));
    const one = statements.splice(0);
    yield* captured(store.getThreadsWithPullRequests(undefined, { includeArchived: true }));
    const linked = statements.splice(0);

    const projects = world.projects.map((project) => ({
      ...project,
      title: project.id,
    }));
    const branchReads = new Map();
    const branchAnswer = (cwd, branch) => {
      const key = `${cwd} ${branch}`;
      const answer = world.branches[key];
      if (!Array.isArray(answer)) return answer ?? null;
      // A list is read in turn, its last entry from then on.
      const at = branchReads.get(key) ?? 0;
      branchReads.set(key, at + 1);
      return answer[Math.min(at, answer.length - 1)];
    };
    const failed = Effect.fail({ _tag: "MadeUpError" });

    const stubs = Layer.mergeAll(
      Layer.succeed(Orchestrator.OrchestratorV2, {
        dispatch: (command) =>
          Effect.sync(() => {
            dispatched.push(
              plain({
                ...command,
                commandId: command.commandId.replace(/:[0-9a-f-]{36}$/u, ""),
              }),
            );
            return { sequence: 0 };
          }),
        streamReactorEvents: () => Stream.fromQueue(events),
      }),
      Layer.succeed(ProjectStore.ProjectStoreV2, {
        listShells: (options) =>
          Effect.succeed(
            options?.projectIds === undefined
              ? projects
              : projects.filter((project) => options.projectIds.includes(project.id)),
          ),
        getShell: (id) =>
          Effect.succeed(Option.fromNullishOr(projects.find((project) => project.id === id))),
      }),
      ServerSettings.layerTest(world.settings),
      Layer.succeed(GitManager.GitManager, {
        branchPullRequest: (input, options) =>
          Effect.suspend(() => {
            lookups.push({
              kind: "branch",
              cwd: input.cwd,
              branch: input.branch,
              refresh: options?.refresh ?? false,
              confirmTerminal: options?.confirmTerminal ?? true,
              freshGitState: options?.freshGitState ?? false,
            });
            const answer = branchAnswer(input.cwd, input.branch);
            return answer === "fail" ? failed : Effect.succeed(answer);
          }),
        invalidateStatus: (cwd) => Effect.sync(() => void lookups.push({ kind: "invalidate", cwd })),
      }),
      Layer.succeed(PullRequestService.PullRequestService, {
        summary: (reference, options) =>
          Effect.suspend(() => {
            lookups.push({
              kind: "summary",
              projectId: reference.projectId,
              repository: reference.repository,
              number: reference.number,
              bypassCache: options?.bypassCache ?? false,
            });
            const answer = world.summaries[`${reference.repository}#${reference.number}`];
            return answer === undefined || answer === "fail" ? failed : Effect.succeed(answer);
          }),
        subscribeMerges: Effect.succeed(Stream.fromQueue(merges)),
        subscribeRefreshes: Stream.fromQueue(refreshes),
      }),
      Layer.succeed(Identity.RepositoryIdentityResolver, {
        resolve: (root) =>
          Effect.sync(() => {
            lookups.push({ kind: "identity", root });
            return { canonicalKey: world.repositoryKey };
          }),
      }),
      Layer.succeed(Terminals.TerminalManager, {
        hasActiveSubprocess: ({ threadId }) =>
          Effect.succeed(world.busyTerminals.includes(threadId)),
        closeOnSettle: () => Effect.void,
      }),
      Layer.succeed(Setup.ProjectSetupScriptRunner, {}),
      Layer.succeed(Pending.PendingSettleScripts, {
        unstarted: [],
        isQueued: () => false,
        isPersisted: () => Effect.succeed(false),
        enqueue: () => Effect.succeed(false),
        settle: () => Effect.void,
        track: () => Effect.void,
      }),
      NodeCrypto.layerSecureRandom,
      NodeFileSystem.layer,
      NodePathLayer.layer,
    );

    const steps = yield* Effect.gen(function* () {
      const service = yield* Service.make;
      const settle = Effect.gen(function* () {
        for (let round = 0; round < 4; round++) {
          yield* Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 5)));
          yield* service.drain;
        }
      });
      const taken = (into) => {
        if (lookups.length > 0) into.lookups = lookups.splice(0).sort(byText);
        if (dispatched.length > 0) into.dispatched = dispatched.splice(0).sort(byText);
        return into;
      };
      yield* service.start();
      yield* settle;
      const steps = [taken({ step: "start" })];
      for (const step of world.steps) {
        if (step.write !== undefined) {
          for (const event of step.write) {
            yield* sink.write({ events: [event] });
            yield* Queue.offer(events, event);
          }
          yield* settle;
          steps.push(
            taken({
              step: "write",
              events: step.write.map((event) => ({
                type: event.type,
                threadId: event.threadId,
                runId: event.payload.id,
                status: event.payload.status,
              })),
              tables: yield* dump,
            }),
          );
        } else if (step.merge !== undefined) {
          const merge = { ...step.merge };
          yield* Queue.offer(merges, merge);
          yield* settle;
          steps.push(taken({ step: "merge", merge }));
        } else if (step.refresh !== undefined) {
          yield* Queue.offer(refreshes, {});
          yield* settle;
          steps.push(taken({ step: "refresh" }));
        } else if (step.settings !== undefined) {
          const settingsService = yield* ServerSettings.ServerSettingsService;
          yield* settingsService.updateSettings(step.settings);
          yield* settle;
          steps.push(taken({ step: "settings", settings: step.settings }));
        } else {
          // One minute at a time, as the sweep repeats a minute after the last.
          const minutes = step.advance / 60_000;
          const sweeps = [];
          for (let minute = 0; minute < minutes; minute++) {
            yield* TestClock.adjust("1 minute");
            yield* settle;
            if (lookups.length > 0 || dispatched.length > 0) sweeps.push(taken({ minute }));
          }
          steps.push({ step: "advance", minutes, sweeps });
        }
      }
      return steps;
    }).pipe(Effect.scoped, Effect.provide(stubs));

    const { events: _, ...rest } = world;
    return {
      statements: { all, one, linked },
      world: { ...rest, steps, tables, candidates },
    };
  }).pipe(Effect.provide(Layer.mergeAll(layers.layerAll, TestClock.layer())));
};

// Who wrote a message, in the words of the index that upstream has for it since 46297a77e, past
// the pin (`talia-store`, migrations/ahead.rs). SQLite uses an index only for its own words.
const AUTHORS = /AND \(\s+json_extract\(message\.payload_json, '\$\.createdBy'\) = 'user'\s+OR \(\s+json_extract\(message\.payload_json, '\$\.createdBy'\) = 'agent'\s+AND json_extract\(message\.payload_json, '\$\.creationSource'\) = 'mcp'\s+\)\s+\)/;
const resuming = (text) =>
  text.replace(
    AUTHORS,
    `AND CASE WHEN json_valid(message.payload_json) THEN
    json_extract(message.payload_json, '$.createdBy') = 'user'
    OR (json_extract(message.payload_json, '$.createdBy') = 'agent'
      AND json_extract(message.payload_json, '$.creationSource') = 'mcp')
  END`,
  );

// The header names each parameter, in the order upstream bound them.
const sqlText = (name, { text, parameters }) => {
  const trimmed = resuming(text)
    .split("\n")
    .map((line) => line.trimEnd())
    .join("\n")
    .trim();
  const bound = parameters.map((value) => `-- ? ${JSON.stringify(value).slice(0, 40)}\n`).join("");
  NodeFS.writeFileSync(
    NodePath.join(sqlDirectory, `${name}.sql`),
    `-- Upstream's statement, written by tests/upstream/make-fixtures.mjs.\n${bound}${trimmed}\n`,
  );
};

NodeFS.mkdirSync(fixtureDirectory, { recursive: true });
NodeFS.mkdirSync(sqlDirectory, { recursive: true });
try {
  const recorded = [];
  for (const world of worlds()) recorded.push(await run(record(world)));
  const { all, one, linked } = recorded[0].statements;
  sqlText("threads", all[0]);
  sqlText("thread", one[0]);
  sqlText("provider_threads", all[1]);
  sqlText("pending_items", all[2]);
  sqlText("linked_threads", linked[0]);
  NodeFS.writeFileSync(
    NodePath.join(fixtureDirectory, "commands.json"),
    `${JSON.stringify(
      COMMANDS.map((command) => ({ command, closes: isChangeRequestCloseCommand(command) })),
      null,
      1,
    )}\n`,
  );
  // Worlds over the same threads share what was read of them.
  const databases = [];
  const list = recorded.map(({ world: { tables, candidates, ...world } }) => {
    const database = JSON.stringify({ tables, candidates });
    let at = databases.indexOf(database);
    if (at < 0) at = databases.push(database) - 1;
    return { ...world, database: at };
  });
  const lines = (values) => `[\n${values.join(",\n")}\n]`;
  NodeFS.writeFileSync(
    NodePath.join(fixtureDirectory, "worlds.json"),
    `{"now":${NOW},\n"databases":${lines(databases)},\n"worlds":${lines(
      list.map((world) => JSON.stringify(world)),
    )}}\n`,
  );
  for (const { world } of recorded) {
    const count = world.steps.flatMap((step) => [step, ...(step.sweeps ?? [])]);
    console.log(
      world.name,
      "candidates",
      world.candidates.length,
      "dispatched",
      count.reduce((sum, step) => sum + (step.dispatched?.length ?? 0), 0),
      "lookups",
      count.reduce((sum, step) => sum + (step.lookups?.length ?? 0), 0),
    );
  }
} finally {
  NodeFS.rmSync(home, { recursive: true, force: true });
}
process.exit(0);

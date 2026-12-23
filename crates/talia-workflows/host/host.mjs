// talia's workflow host. SECURITY: this process runs the workflow definition
// files, which are programs, with the rights of the server's user. Only
// `src/exec.rs` starts it, and only on files of the workflows folder.
//
// The server sends one JSON request per line on descriptor 3, so that stdin is
// free for what a step starts and reads nothing. An answer is one line on
// stdout that starts with the marker given as the first argument; whatever else
// a workflow or a program it starts prints there is the server's to log.
import * as NodeAsyncHooks from "node:async_hooks";
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeNet from "node:net";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import * as V from "./vendor.mjs";

const { Cause, Context, Duration, Effect, Fiber, Option, Schedule, Schema, SchemaAST } = V;

const marker = process.argv[2];
const stdoutWrite = process.stdout.write.bind(process.stdout);
// `console.log` of a workflow goes to the log, never between two answers.
process.stdout.write = process.stderr.write.bind(process.stderr);
const send = (message) => stdoutWrite(`\n${marker}${JSON.stringify(message)}\n`);

// ---- upstream's words for an error (`workflow.ts`, `text`)

const splitsSurrogatePair = (value, offset) =>
  offset > 0 &&
  offset < value.length &&
  value.charCodeAt(offset - 1) >= 0xd800 &&
  value.charCodeAt(offset - 1) <= 0xdbff &&
  value.charCodeAt(offset) >= 0xdc00 &&
  value.charCodeAt(offset) <= 0xdfff;

const cutGraphemes = (value, maxLength) => {
  const prefix = V.graphemePrefix(value, maxLength);
  if (prefix || maxLength <= 0 || !value) return prefix;
  return value.slice(0, splitsSurrogatePair(value, maxLength) ? maxLength - 1 : maxLength);
};
const detailCut = (value) => cutGraphemes(value, 2_000);

const text = (error) => {
  if (typeof error === "string") return detailCut(error);
  if (typeof error !== "object" || error === null) return String(error);
  const message =
    typeof error.message === "string" && error.message !== ""
      ? error.message
      : typeof error.reason === "string"
        ? error.reason
        : "Unknown error";
  return detailCut(error.cause === undefined ? message : `${message}: ${text(error.cause)}`);
};

// ---- what a running workflow asks of the server, which keeps all state

/** The calls waiting for the server's answer, by number. */
const calls = new Map();
let asked = 0;

const ask = (run, op, fields = {}) =>
  Effect.callback((resume) => {
    const call = ++asked;
    calls.set(call, (reply) =>
      resume(
        reply.error === undefined ? Effect.succeed(reply.ok) : Effect.die(new Error(reply.error)),
      ),
    );
    send({ call, run: run.runId, op, ...fields });
    return Effect.sync(() => calls.delete(call));
  });

/** One pass over a run's body (`workflow.ts`, `RunContext`). */
const RunContext = Context.Service("t3/workflows/workflow/RunContext");

const PLACE_PREFIX = "@pool:";
const END_STEP = "onEnd";
// Once, unless asked: a step that posts or merges must not do it again after a lost reply.
const DEFAULT_RETRY = { times: 0 };
const END_RETRY = { times: 3, schedule: Schedule.exponential("2 seconds") };

/** Takes `name` for one step of the run: results and the step list are both kept by name. */
const claim = (name, internal = false) =>
  Effect.flatMap(RunContext, (run) => {
    if (name === END_STEP && !internal) {
      return Effect.die(
        new Error(
          `"${END_STEP}" is the name of workflow ${run.workflow}'s cleanup step. Name this step something else.`,
        ),
      );
    }
    if (typeof name === "string" && name.startsWith(PLACE_PREFIX) && !internal) {
      return Effect.die(
        new Error(
          `Names starting with "${PLACE_PREFIX}" are kept for the steps that queue for a place in a pool. Name "${name}" in workflow ${run.workflow} something else.`,
        ),
      );
    }
    if (run.names.has(name)) {
      return Effect.die(
        new Error(
          `Two steps in workflow ${run.workflow} are named "${name}". Names are unique in a run.`,
        ),
      );
    }
    run.names.add(name);
    return Effect.succeed(run);
  });

/** Where in `value` JSON cannot hold what it finds, with `undefined` counted only when `strict`. */
const notJson = (value, at, strict) => {
  if (value === null || typeof value === "string" || typeof value === "boolean") return undefined;
  if (typeof value === "number") return Number.isFinite(value) ? undefined : `${at} is ${value}`;
  if (value === undefined) return strict ? `${at} is undefined` : undefined;
  if (Array.isArray(value)) {
    for (const [index, item] of value.entries()) {
      const found = notJson(item, `${at}[${index}]`, strict);
      if (found !== undefined) return found;
    }
    return undefined;
  }
  const proto = typeof value === "object" ? Object.getPrototypeOf(value) : undefined;
  if (proto !== Object.prototype && proto !== null) {
    return `${at} is ${typeof value === "object" ? (proto?.constructor?.name ?? "an object") : `a ${typeof value}`}`;
  }
  for (const [key, field] of Object.entries(value)) {
    const found = notJson(field, `${at}.${key}`, strict);
    if (found !== undefined) return found;
  }
  return undefined;
};

/** A value that did not encode, said with where JSON could not hold it. */
const encodeFailure = (what, error, value) => {
  const where = notJson(value, what, true);
  return where === undefined ? text(error) : `${text(error)}: ${where}`;
};

class StepFailed extends Error {
  _tag = "StepFailed";
  constructor(step, reason) {
    super(`${step}: ${reason}`);
    this.step = step;
    this.reason = reason;
  }
}

class WorkflowStop extends Error {
  _tag = "WorkflowStop";
  constructor(reason, skipped) {
    super(reason);
    this.reason = reason;
    this.skipped = skipped;
  }
}

/** What happens once per run: a replay gets what the server kept of it. */
const activity = (run, action, execute) =>
  Effect.flatMap(ask(run, "activity", { action }), (known) =>
    "done" in known ? Effect.succeed(known.done) : execute,
  );

/**
 * `work` to its end, which no interrupt of the pass reaches: a step that may be writing is not cut
 * off and done a second time (upstream runs it as an uninterruptible activity). On a fiber of its
 * own, so what `work` interrupts itself, as a `timeout` in it does, still works.
 */
const toItsEnd = (work) =>
  Effect.uninterruptible(Effect.flatMap(Effect.forkChild(Effect.interruptible(work)), Fiber.join));

/**
 * The journaled action of the step `name`. A failure marks the step failed and
 * pauses the run there; resuming the run executes it again.
 */
const journaled = (run, name, action, codec, execute) => {
  const decode = Schema.decodeEffect(codec);
  const encode = Schema.encodeEffect(codec);
  return activity(
    run,
    action,
    execute.pipe(
      // A result the journal cannot store is this step's failure.
      Effect.flatMap((value) =>
        encode(value).pipe(
          Effect.catch((error) =>
            Effect.die(new Error(encodeFailure("the result", error, value))),
          ),
        ),
      ),
      Effect.catchCause((cause) =>
        Cause.hasInterruptsOnly(cause)
          ? Effect.failCause(cause)
          : Effect.fail(new StepFailed(name, text(Cause.squash(cause)))),
      ),
      Effect.tapError((error) => ask(run, "step.failed", { name, reason: error.reason })),
      Effect.tap((json) => ask(run, "step.completed", { name, action, value: json })),
      Effect.map((json) => JSON.parse(JSON.stringify(json ?? null))),
      toItsEnd,
    ),
  ).pipe(
    Effect.ensuring(Effect.sync(() => endIfCancelled(run))),
    Effect.flatMap((json) => Effect.orDie(decode(json))),
  );
};

/** A run cancelled while a step ran ends once no step of it does. */
const endIfCancelled = (run) => {
  const held = running.get(run.runId);
  if (run.cancelled && run.steps === 0 && held?.context === run) {
    Effect.runFork(Fiber.interrupt(held.fiber));
  }
};

// ---- what waits: `wait`, `ask` and `sleep` (`workflow.ts`, `workflowAgent.ts`)

const finite = [Schema.isFinite()];
// JSON carries a bare `Schema.Number` as a number or the text "Infinity", "-Infinity" or "NaN",
// and that form drops the number's own checks. Whoever writes the value is told a finite number
// with its checks instead. Transformations and recursion keep their own form.
const finiteNumbers = (ast) => {
  if (ast.encoding !== undefined) return ast;
  if (SchemaAST.isNumber(ast)) {
    return new SchemaAST.Number(
      ast.annotations,
      ast.checks === undefined ? finite : [...ast.checks, ...finite],
      undefined,
      ast.context,
    );
  }
  if (SchemaAST.isObjects(ast)) {
    return new SchemaAST.Objects(
      ast.propertySignatures.map(
        (field) => new SchemaAST.PropertySignature(field.name, finiteNumbers(field.type)),
      ),
      ast.indexSignatures.map(
        (index) => new SchemaAST.IndexSignature(index.parameter, finiteNumbers(index.type)),
      ),
      ast.annotations,
      ast.checks,
      undefined,
      ast.context,
      ast.encodingChecks,
    );
  }
  if (SchemaAST.isArrays(ast)) {
    return new SchemaAST.Arrays(
      ast.isMutable,
      ast.elements.map(finiteNumbers),
      ast.rest.map(finiteNumbers),
      ast.annotations,
      ast.checks,
      undefined,
      ast.context,
      ast.encodingChecks,
    );
  }
  if (SchemaAST.isUnion(ast)) {
    return new SchemaAST.Union(
      ast.types.map(finiteNumbers),
      ast.options,
      ast.annotations,
      ast.checks,
      undefined,
      ast.context,
      ast.encodingChecks,
    );
  }
  return ast;
};

/** What a value must look like, as JSON Schema; `closed` objects turn down keys they do not name. */
const jsonSchemaOf = (schema, closed = false) => {
  const document = Schema.toJsonSchemaDocument(
    Schema.make(finiteNumbers(schema.ast)),
    closed ? { onExcessProperty: "error" } : undefined,
  );
  return { ...document.schema, $defs: document.definitions };
};

/** Ends with the value that woke the wait; `None` when it ran out of time or was withdrawn. */
const waitClaimed = (run, kind, name, options) => {
  const decode = Schema.decodeEffect(Schema.toCodecJson(options.returns));
  const action = `wait/${name}`;
  const woken = Effect.gen(function* () {
    const timeout =
      options.timeout === undefined ? undefined : Duration.fromInputUnsafe(options.timeout);
    const request = {
      name,
      kind,
      schema: jsonSchemaOf(options.returns),
      request: options.request,
      channel: options.channel,
      pool: options.pool,
      watch: options.watch,
      timeoutMs:
        timeout === undefined || !Duration.isFinite(timeout)
          ? undefined
          : Duration.toMillis(timeout),
    };
    let woke = yield* ask(run, "wait", request);
    // The kept signals this wait could not read, so none is given to it twice.
    const passed = [];
    for (let again = 1; !woke.expired; again++) {
      const read = yield* Effect.exit(decode(woke.value));
      if (read._tag === "Success") break;
      if (woke.taken !== undefined) passed.push(woke.taken.signalId);
      yield* ask(run, "wait.reopen", {
        name,
        again,
        passed,
        problem: `It was signalled with a value it cannot read, and waits again: ${text(Cause.squash(read.cause))}`,
      });
      woke = yield* ask(run, "wait", request);
    }
    yield* ask(run, "wait.close", { name, action, woke });
    return woke;
  });
  return activity(run, action, woken).pipe(
    Effect.flatMap((woke) =>
      woke.expired
        ? Effect.succeed(Option.none())
        : Effect.map(Effect.orDie(decode(woke.value)), Option.some),
    ),
  );
};

const waitAs = (kind, name, options) =>
  Effect.flatMap(claim(name), (run) => waitClaimed(run, kind, name, options));

const wait = (name, options) => {
  V.checkOptions(`wait("${name}")`, options, ["returns", "timeout", "channel"]);
  return Effect.orDie(waitAs("wait", name, options));
};

const sleep = (name, duration) =>
  Effect.suspend(() => {
    const length = V.durationOf(`sleep("${name}")`, duration);
    if (!Duration.isFinite(length)) {
      throw new Error(
        `sleep("${name}") needs a finite duration. Use wait(...) to wait without a timeout.`,
      );
    }
    return Effect.flatMap(claim(name), (run) =>
      activity(
        run,
        `sleep/${name}`,
        ask(run, "sleep", { name, action: `sleep/${name}`, millis: Duration.toMillis(length) }),
      ),
    );
  }).pipe(Effect.asVoid);

const ASK_OPTIONS = ["title", "choices", "kind", "data", "links", "timeout"];
const ASK_CHOICE_OPTIONS = ["value", "description", "requireReason"];
const ASK_LINK_OPTIONS = ["label", "url"];
const answeredFields = {
  answeredBy: Schema.optional(Schema.String),
  answeredBySession: Schema.optional(Schema.String),
  answeredAt: Schema.optional(Schema.String),
};
const givenReason = Schema.String.check(Schema.isPattern(/\S/));

const readChoice = (name, choice) => {
  if (typeof choice === "string") return { value: choice };
  if (typeof choice !== "object" || choice === null) {
    throw new Error(`ask("${name}")'s choices are text or \`{ value, description?, requireReason? }\`.`);
  }
  V.checkOptions(`ask("${name}")'s choice`, choice, ASK_CHOICE_OPTIONS);
  const { value, description, requireReason } = choice;
  if (
    typeof value !== "string" ||
    (description !== undefined && typeof description !== "string") ||
    (requireReason !== undefined && typeof requireReason !== "boolean")
  ) {
    throw new Error(
      `ask("${name}")'s choice takes \`value\` and \`description\` as text and \`requireReason\` as true or false.`,
    );
  }
  return {
    value,
    ...(description === undefined || description.trim() === "" ? {} : { description }),
    ...(requireReason === true ? { requireReason } : {}),
  };
};

const readLink = (name, link) => {
  if (typeof link === "object" && link !== null) {
    V.checkOptions(`ask("${name}")'s link`, link, ASK_LINK_OPTIONS);
    const { label, url } = link;
    if (typeof label === "string" && label.trim() !== "" && typeof url === "string") {
      const protocol = URL.parse(url)?.protocol;
      if (protocol === "https:" || protocol === "http:") return { label, url };
    }
  }
  throw new Error(`ask("${name}")'s links are \`{ label, url }\`, each with an http or https url.`);
};

/** A question a person answers with one of \`choices\`; \`None\` when the timeout passes first. */
const askPerson = (name, options) =>
  Effect.suspend(() => {
    V.checkOptions(`ask("${name}")`, options, ASK_OPTIONS);
    const kind = options.kind;
    if (kind !== undefined && typeof kind !== "string") {
      throw new Error(
        `ask("${name}")'s kind is the name of one of the workflow's \`asks\`, as text.`,
      );
    }
    if (options.links !== undefined && !Array.isArray(options.links)) {
      throw new Error(`ask("${name}")'s links are a list of \`{ label, url }\`.`);
    }
    const choices = options.choices.map((choice) => readChoice(name, choice));
    const links = (options.links ?? []).map((link) => readLink(name, link));
    const values = choices.map((choice) => choice.value);
    const needReason = choices.filter((choice) => choice.requireReason).map((c) => c.value);
    const free = values.filter((value) => !needReason.includes(value));
    const answer = (picks, reason) =>
      Schema.Struct({ choice: Schema.Literals(picks), reason, ...answeredFields });
    const optionalReason = answer(free, Schema.optional(Schema.String));
    const requiredReason = answer(needReason, givenReason);
    const returns =
      needReason.length === 0
        ? optionalReason
        : free.length === 0
          ? requiredReason
          : Schema.Union([optionalReason, requiredReason]);
    const described = choices.filter(
      (choice) => choice.description !== undefined || choice.requireReason,
    );
    return Effect.orDie(
      waitAs("ask", name, {
        returns,
        timeout: options.timeout,
        request: {
          title: options.title,
          // Plain values, so a client that knows no \`choiceDetails\` still offers every choice.
          choices: values,
          ...(described.length === 0 ? {} : { choiceDetails: described }),
          ...(links.length === 0 ? {} : { links }),
          ...(kind === undefined ? {} : { kind }),
          ...(options.data === undefined ? {} : { data: options.data }),
        },
      }),
    );
  });

const checkStepOptions = (what, options) => {
  V.checkOptions(what, options, ["returns", "retry"]);
  V.checkOptions(`${what}'s retry`, options?.retry, ["times", "schedule"]);
};

const stepAs = (claimed, name, options, code, settle = (tried) => tried) =>
  Effect.flatMap(claimed, (run) => {
    const retry = options.retry ?? DEFAULT_RETRY;
    // Made per try, so a retry counts as an attempt. A step that dies is a failed
    // try like any other, so `retry` runs it again.
    const execute = Effect.andThen(
      ask(run, "step.started", { name }),
      Effect.acquireUseRelease(
        Effect.sync(() => run.steps++),
        () => Effect.suspend(() => inStepContext(run, name, code)),
        () => Effect.sync(() => run.steps--),
      ),
    ).pipe(
      Effect.catchCause((cause) =>
        Cause.hasDies(cause) && !Cause.hasInterrupts(cause)
          ? Effect.fail(Cause.squash(cause))
          : Effect.failCause(cause),
      ),
    );
    return journaled(
      run,
      name,
      `step/${name}`,
      Schema.toCodecJson(options.returns),
      settle(
        retry.times === 0
          ? execute
          : Effect.retry(execute, {
              times: retry.times,
              ...(retry.schedule === undefined ? {} : { schedule: retry.schedule }),
            }),
      ),
    );
  });

// ---- what only the code of a `step` or an `onEnd` may use (`stepServices.ts`)

const StepContext = Context.Service("t3/workflows/stepServices/StepContext");
/** `code` as the step `name` of `run`, made anew for each try, so it numbers its signals anew. */
const inStepContext = (run, name, code) =>
  Effect.provideService(code, StepContext, { run, name, sent: new Map() });
const inStep = (use) => Effect.flatMap(StepContext, use);

const nameOf = (workflow) => (typeof workflow === "string" ? workflow : workflow.name);

const signal = (address, value, options) =>
  inStep((at) => {
    V.checkOptions(
      "signal's address",
      address,
      "runId" in address ? ["runId", "wait"] : ["workflow", "channel"],
    );
    V.checkOptions("signal", options, ["id", "ttl"]);
    const to =
      "runId" in address
        ? { runId: address.runId, wait: address.wait }
        : { workflow: nameOf(address.workflow), channel: address.channel };
    const key = (
      "runId" in to ? ["run", to.runId, to.wait] : ["key", to.workflow, to.channel]
    )
      .map(encodeURIComponent)
      .join("/");
    // A retry that sends the same again is not a new signal.
    const before = at.sent.get(key) ?? 0;
    at.sent.set(key, before + 1);
    const ttl =
      options?.ttl === undefined ? undefined : Duration.toMillis(Duration.fromInputUnsafe(options.ttl));
    return ask(at.run, "signal", {
      address: to,
      value,
      id: options?.id ?? `${at.run.runId}/${at.name}/signal/${key}/${before}`,
      ttlMs: ttl === undefined || !Number.isFinite(ttl) ? undefined : Math.max(ttl, 0),
      keep: ttl === Infinity,
    });
  });

const signalAll = (address, value) =>
  inStep((at) => {
    V.checkOptions("signalAll's address", address, ["channel", "workflow"]);
    return ask(at.run, "signalAll", {
      channel: address.channel,
      workflow: address.workflow === undefined ? undefined : nameOf(address.workflow),
      value,
    });
  });

/** A new run of `workflow`, or the one there is under `key`. */
const startRun = (run, workflow, payload, key, parent, subject) =>
  Schema.encodeUnknownEffect(Schema.toCodecJson(workflow.payload))(payload).pipe(
    Effect.catch((error) =>
      Effect.die(new Error(`The payload does not fit workflow ${workflow.name}: ${text(error)}`)),
    ),
    Effect.flatMap((input) =>
      ask(run, "start", {
        workflow: workflow.name,
        version: workflow.version,
        input,
        key,
        parent,
        subject,
      }),
    ),
  );

const start = (workflow, payload, options) =>
  inStep((at) => {
    V.checkOptions("start", options, ["key", "subject"]);
    if (options.subject !== undefined) checkSubject("start's subject", options.subject);
    return startRun(at.run, workflow, payload, options.key, undefined, options.subject);
  });

const cancel = (runId, reason) =>
  inStep((at) => {
    // Cancelling interrupts the run, and this step is the run.
    if (runId === at.run.runId) {
      return Effect.die(
        new Error("A run cannot cancel itself. End it from its body with `stop`."),
      );
    }
    return ask(at.run, "cancel", { target: runId, reason });
  });

const withdraw = (options) =>
  inStep((at) => {
    V.checkOptions("withdraw", options, ["run", "name", "reason"]);
    return ask(at.run, "withdraw", {
      target: options.run,
      name: options.name,
      reason: options.reason,
    });
  });

const RUNS_OPTIONS = [
  "workflow",
  "status",
  "keyPrefix",
  "kind",
  "tag",
  "subject",
  "before",
  "limit",
];
const runs = (filter) =>
  inStep((at) => {
    V.checkOptions("runs", filter, RUNS_OPTIONS);
    const limit = filter?.limit;
    if (limit !== undefined && !(Number.isInteger(limit) && limit >= 1 && limit <= 500)) {
      throw new Error(`runs' \`limit\` is a whole number from 1 to 500, not ${String(limit)}.`);
    }
    if (filter?.subject !== undefined) checkSubject("runs' subject", filter.subject);
    return ask(at.run, "runs", {
      filter: {
        ...filter,
        workflow: filter?.workflow === undefined ? undefined : nameOf(filter.workflow),
      },
    });
  });

// ---- the project's tracker and git host (`forgeApi.ts`); the server does each

class WorkflowForgeError extends Error {
  _tag = "WorkflowForgeError";
  constructor(reason, cause) {
    super(reason);
    this.reason = reason;
    // What the tracker or the host said, which the step's text ends with.
    if (cause !== undefined) this.cause = cause;
  }
}

const forge = (name, args) =>
  inStep((at) =>
    ask(at.run, "forge", { step: at.name, name, args }).pipe(
      Effect.flatMap((reply) =>
        reply.problem === undefined
          ? Effect.succeed(reply.value ?? undefined)
          : Effect.fail(new WorkflowForgeError(reply.problem, reply.cause)),
      ),
    ),
  );

const issues = {
  opened: V.issuesOpened,
  list: (query) => {
    V.checkOptions("issues.list", query, [
      "project",
      "state",
      "labels",
      "query",
      "assignee",
      "sort",
      "limit",
    ]);
    return forge("issues.list", { query });
  },
  read: (address) => forge("issues.read", { address }),
  comment: (address, body) => forge("issues.comment", { address, body }),
  setState: (address, state) => forge("issues.setState", { address, state }),
  create: (input) => {
    V.checkOptions("issues.create", input, ["project", "title", "body", "labels", "assignees"]);
    return forge("issues.create", { input });
  },
};

const PullRequestStanding = Schema.Struct({
  state: Schema.Literals(["open", "closed", "merged"]),
  checks: Schema.Literals(["passing", "failing", "pending", "none"]),
  mergeability: Schema.Literals(["mergeable", "conflicting", "unknown"]),
  url: Schema.String,
});

const pullRequests = {
  opened: V.pullRequestsOpened,
  list: (query) => {
    V.checkOptions("pullRequests.list", query, ["project", "state", "query", "limit"]);
    return forge("pullRequests.list", { query });
  },
  read: (address) => forge("pullRequests.read", { address }),
  comment: (address, body) => forge("pullRequests.comment", { address, body }),
  act: (address, action, options) => {
    V.checkOptions("pullRequests.act", options, ["mergeMethod"]);
    return forge("pullRequests.act", { address, action, mergeMethod: options?.mergeMethod });
  },
  /** In the body: until the pull request gets there, or nothing after `timeout`. */
  wait: (name, pullRequest, options) => {
    V.checkOptions(`pullRequests.wait("${name}")`, options, ["until", "timeout"]);
    return Effect.orDie(
      waitAs("wait", name, {
        returns: PullRequestStanding,
        timeout: options.timeout,
        watch: {
          kind: "pullRequest",
          until: options.until,
          // Only the address: a listing's row carries far more than a wait needs to keep.
          pullRequest:
            "url" in pullRequest && "project" in pullRequest
              ? { project: pullRequest.project, url: pullRequest.url }
              : {
                  projectId: pullRequest.projectId,
                  host: pullRequest.host,
                  repository: pullRequest.repository,
                  number: pullRequest.number,
                },
        },
      }),
    );
  },
};

/** State that outlives a run and is shared by every workflow on this server. */
let storeLock = Promise.resolve();
const lockStore = Effect.promise(async () => {
  const before = storeLock;
  let release;
  storeLock = new Promise((resolve) => (release = resolve));
  await before;
  return release;
});
const Transaction = Context.Service("t3/workflows/stepServices/Transaction");

/** `use` alone on the store: with the transaction it is in, or `undefined`. */
const onStore = (use) =>
  Effect.flatMap(Effect.serviceOption(Transaction), (open) =>
    Option.isSome(open)
      ? use(open.value)
      : Effect.acquireUseRelease(
          lockStore,
          () => use(undefined),
          (release) => Effect.sync(release),
        ),
  );

const storeGet = (key) =>
  inStep((at) =>
    onStore((writes) =>
      writes?.has(key)
        ? Effect.succeed(writes.get(key))
        : Effect.map(ask(at.run, "store.get", { key }), (held) => held.value),
    ),
  );

/** `valueJson` null removes the key. */
const storeWrite = (key, valueJson) =>
  inStep((at) =>
    onStore((writes) =>
      writes === undefined
        ? ask(at.run, "store.write", { writes: [[key, valueJson]] })
        : Effect.sync(() => void writes.set(key, valueJson)),
    ),
  );

const byBytes = (a, b) => Buffer.compare(Buffer.from(a.key), Buffer.from(b.key));

const storeList = (prefix) =>
  inStep((at) =>
    onStore((writes) =>
      Effect.map(ask(at.run, "store.list", { prefix }), (rows) => {
        const held = new Map(rows);
        for (const [key, value] of writes ?? []) {
          if (!key.startsWith(prefix)) continue;
          if (value === null) held.delete(key);
          else held.set(key, value);
        }
        return [...held].map(([key, valueJson]) => ({ key, valueJson })).toSorted(byBytes);
      }),
    ),
  );

/** Several reads and writes as one: all of them happen, or none. */
const transaction = (effect) =>
  Effect.flatMap(Effect.serviceOption(Transaction), (open) => {
    if (Option.isSome(open)) return effect;
    const writes = new Map();
    return inStep((at) =>
      Effect.acquireUseRelease(
        lockStore,
        () =>
          Effect.provideService(effect, Transaction, writes).pipe(
            Effect.tap(() =>
              writes.size === 0 ? Effect.void : ask(at.run, "store.write", { writes: [...writes] }),
            ),
          ),
        (release) => Effect.sync(release),
      ),
    );
  });

class StoreValueError extends Error {
  _tag = "StoreValueError";
  constructor(key, problem) {
    super(`The stored value at ${key} does not fit its schema: ${problem}`);
    this.key = key;
    this.problem = problem;
  }
}

const entry = (key, schema) => {
  const codec = Schema.fromJsonString(Schema.toCodecJson(schema));
  const decode = Schema.decodeEffect(codec);
  const encode = Schema.encodeEffect(codec);
  const invalid = (error) => new StoreValueError(key, String(error));
  const read = Effect.flatMap(storeGet(key), (held) =>
    held === undefined || held === null
      ? Effect.succeed(Option.none())
      : Effect.mapBoth(decode(held), { onFailure: invalid, onSuccess: Option.some }),
  );
  const write = (value) =>
    encode(value).pipe(
      Effect.mapError(invalid),
      Effect.flatMap((json) => storeWrite(key, json)),
    );
  return {
    key,
    get: read,
    set: write,
    delete: storeWrite(key, null),
    update: (change) =>
      transaction(
        Effect.gen(function* () {
          const next = change(yield* read);
          if (next === undefined) {
            yield* storeWrite(key, null);
            return Option.none();
          }
          yield* write(next);
          return Option.some(next);
        }),
      ),
  };
};

const entries = (prefix, schema) => {
  const decode = Schema.decodeEffect(Schema.fromJsonString(Schema.toCodecJson(schema)));
  return Effect.flatMap(storeList(prefix), (rows) =>
    Effect.forEach(rows, (row) =>
      Effect.mapBoth(decode(row.valueJson), {
        onFailure: (error) => new StoreValueError(row.key, String(error)),
        onSuccess: (value) => ({ key: row.key, value }),
      }),
    ),
  );
};

const store = { entry, entries, transaction };

// ---- another run as part of this one (`workflow.ts`, `invoke`)

const ChildEnd = Schema.Struct({
  outcome: Schema.Literals(["completed", "stopped", "skipped", "cancelled"]),
  value: Schema.Json,
  reason: Schema.optional(Schema.String),
});

const invoke = (name, workflow, payload, options) => {
  if (typeof workflow !== "object" || workflow === null || typeof workflow.name !== "string") {
    return Effect.die(
      new Error(
        `invoke takes the workflow definition, not its name: invoke("${name}", …) was given ${JSON.stringify(workflow)}. Pass what workflow(…) returned.`,
      ),
    );
  }
  V.checkOptions(`invoke("${name}")`, options, ["key"]);
  return Effect.orDie(
    Effect.gen(function* () {
      // Taken before the child starts: a name already used would refuse the wait after it.
      const run = yield* claim(name);
      const parent = { runId: run.runId, wait: name };
      yield* step(
        `${name}/start`,
        { returns: Schema.String },
        inStep((at) =>
          startRun(at.run, workflow, payload, options?.key ?? `${run.runId}/${name}`, parent),
        ).pipe(Effect.map((started) => started.runId)),
      );
      const ended = yield* waitClaimed(run, "wait", name, { returns: ChildEnd });
      if (Option.isNone(ended)) {
        return yield* Effect.fail(new StepFailed(name, "the wait ended without an outcome"));
      }
      if (ended.value.outcome !== "completed") {
        return { outcome: ended.value.outcome, reason: ended.value.reason ?? "" };
      }
      const value = yield* Schema.decodeEffect(Schema.toCodecJson(workflow.returns))(
        ended.value.value,
      ).pipe(Effect.mapError((error) => new StepFailed(name, text(error))));
      return { outcome: "completed", value };
    }),
  );
};

const step = (name, options, code) => {
  checkStepOptions(`step("${name}")`, options);
  return Effect.orDie(stepAs(claim(name), name, options, code));
};

/** As `step`, but a failure left after the retries comes back as `failed` with the reason. */
const stepTry = (name, options, code) => {
  checkStepOptions(`step.try("${name}")`, options);
  const returns = Schema.Union([
    Schema.Struct({ outcome: Schema.Literal("done"), value: options.returns }),
    Schema.Struct({ outcome: Schema.Literal("failed"), reason: Schema.String }),
  ]);
  return Effect.orDie(
    stepAs(claim(name), name, { returns, retry: options.retry }, code, (tried) =>
      tried.pipe(
        Effect.map((value) => ({ outcome: "done", value })),
        Effect.catchCause((cause) =>
          Cause.hasInterruptsOnly(cause)
            ? Effect.failCause(cause)
            : Effect.succeed({ outcome: "failed", reason: text(Cause.squash(cause)) }),
        ),
      ),
    ),
  );
};
step.try = stepTry;

/** A write of the run made once, under a name numbered by how many came before in the body. */
const numbered = (kind, op, fields) =>
  Effect.flatMap(RunContext, (current) => {
    let n = 0;
    while (current.names.has(`${kind}/${n}`)) n++;
    const name = `${kind}/${n}`;
    return Effect.flatMap(claim(name), (run) =>
      activity(run, name, ask(run, op, { action: name, ...fields })),
    );
  }).pipe(Effect.asVoid, Effect.orDie);

const title = (value, ...rest) => {
  // Files are not type-checked, so `title("name", text)` would title the run "name".
  if (typeof value !== "string" || rest.length > 0) {
    throw new Error("title takes only the text, as in title(`Release ${name}`), and no step name.");
  }
  return numbered("title", "title", { title: value });
};

const tags = (values, ...rest) => {
  if (
    !Array.isArray(values) ||
    rest.length > 0 ||
    // Array.from fills a gap, as in `tags([, "pr"])`, which `some` would step over.
    Array.from(values).some((value) => typeof value !== "string" || value.trim() === "")
  ) {
    throw new Error('tags takes one list of words, as in tags(["pr", "backlog"]).');
  }
  return numbered("tags", "tags", { tags: [...new Set(values)] });
};

const SUBJECT_EXAMPLE =
  "an issue or pull request a trigger or listing gave, { threadId }, or a web address";

/** Refuses what cannot be a subject; the server reads the fields of an object. */
const checkSubject = (what, value) => {
  if (typeof value !== "string") {
    if (typeof value !== "object" || value === null || Array.isArray(value)) {
      throw new Error(`${what} takes ${SUBJECT_EXAMPLE}.`);
    }
    return;
  }
  if (!URL.canParse(value) || !/^https?:$/.test(new URL(value).protocol)) {
    throw new Error(`${what} takes ${SUBJECT_EXAMPLE}; "${value}" is not a web address.`);
  }
};

const subject = (value, ...rest) => {
  if (rest.length > 0) {
    throw new Error("subject takes only what the run is about, and no step name.");
  }
  checkSubject("subject", value);
  return numbered("subject", "subject", { subject: value });
};

const stop = (reason) => Effect.fail(new WorkflowStop(reason));
const skip = (reason) => Effect.fail(new WorkflowStop(reason, true));

// ---- what a workflow file is handed (`api.ts`)

/** The pools the code running here holds a place in, and what took each. */
const PoolsHeld = Context.Reference("t3/workflows/workflow/PoolsHeld", {
  defaultValue: () => new Map(),
});

/**
 * Holds a place in `pool` while `body` runs, waiting first in line for one when it is full. With
 * `untilRunEnds` the place is kept past `body`, through `onEnd`, until the run ends or pauses.
 */
const holding = (name, pool, limit, body, untilRunEnds = false) =>
  Effect.gen(function* () {
    // Waiting for a place in a pool while holding one in it is a run that can wait for itself.
    const around = yield* PoolsHeld;
    if (around.has(pool)) {
      const outer = around.get(pool) === "concurrency";
      const workflowName = (yield* RunContext).workflow;
      return yield* Effect.die(
        new Error(
          `within("${pool}") in workflow ${workflowName} is called inside ${
            outer ? `its concurrency, which is the pool "${pool}"` : `within("${pool}")`
          }. A run cannot wait for a place in a pool it already holds one in: it could wait for itself. Take the inner one out, or name it another pool.`,
        ),
      );
    }
    const run = yield* claim(name, true);
    yield* Effect.orDie(
      waitClaimed(run, "queue", name, { returns: Schema.Null, pool: { name: pool, size: limit } }),
    );
    const inside = Effect.provideService(
      body,
      PoolsHeld,
      new Map(around).set(pool, untilRunEnds ? "concurrency" : "within"),
    );
    if (untilRunEnds) return yield* inside;
    // A run that pauses or ends inside gives its place back there; this is the body finishing,
    // or failing in a way its caller may catch and carry on from.
    const leave = Effect.orDie(ask(run, "place.left", { name }));
    const value = yield* inside.pipe(
      Effect.tapError((error) => (error?._tag === "StepFailed" ? Effect.void : leave)),
    );
    yield* leave;
    return value;
  });

/** A place of `limit` in the pool, shared by every run on the server, held while `body` runs. */
const within = (pool, options, body) => {
  if (typeof pool !== "string" || pool.trim() === "") {
    throw new Error(
      'within takes the pool\'s name first, as in within("builders", { limit: 4 }, …).',
    );
  }
  V.checkOptions(`within("${pool}")`, options, ["limit"]);
  checkLimit(`within("${pool}")`, options?.limit);
  return Effect.flatMap(RunContext, (current) => {
    // Numbered by how many came before in the body, which a replay walks the same way.
    let n = 1;
    const named = (index) => `${PLACE_PREFIX}${pool}${index === 1 ? "" : `#${index}`}`;
    while (current.names.has(named(n))) n++;
    return holding(named(n), pool, options.limit, body);
  });
};

const checkLimit = (what, limit) => {
  if (typeof limit !== "number" || !Number.isInteger(limit) || limit < 1) {
    throw new Error(`${what} takes a whole number of places of 1 or more, as in { limit: 4 }.`);
  }
};

const checkAskKinds = (workflow, asks) => {
  if (asks === undefined) return {};
  const example = 'as in asks: { feature: "Feature wanted?" }';
  if (typeof asks !== "object" || asks === null || Array.isArray(asks)) {
    throw new Error(`workflow("${workflow}")'s asks is each kind with its label, ${example}.`);
  }
  for (const [kind, label] of Object.entries(asks)) {
    if (kind.trim() === "" || typeof label !== "string" || label.trim() === "") {
      throw new Error(
        `workflow("${workflow}")'s asks gives the kind "${kind}" no label. Each kind takes one, ${example}.`,
      );
    }
  }
  return { ...asks };
};

const ANY_JSON = Schema.UndefinedOr(Schema.Json);
const DEFAULT_RESUME_AFTER = ["5 minutes", "20 minutes", "80 minutes"];

/** `T3.workflow` (`workflow.ts`): the checks of a definition and the definition. */
const defineWorkflow = (name, options, body) => {
  V.checkOptions(`workflow("${name}")`, options, [
    "version",
    "payload",
    "returns",
    "resumeAfter",
    "triggers",
    "asks",
    "concurrency",
    "onEnd",
  ]);
  if (!Schema.isSchema(options.payload)) {
    throw new Error(
      `workflow("${name}") needs a \`payload\` schema, as in { payload: Schema.Struct({}) }.`,
    );
  }
  if (options.returns !== undefined && !Schema.isSchema(options.returns)) {
    throw new Error(`workflow("${name}")'s \`returns\` must be a schema.`);
  }
  if (options.concurrency !== undefined) {
    checkLimit(`workflow("${name}")'s concurrency`, options.concurrency);
  }
  for (const rest of options.resumeAfter ?? [])
    V.durationOf(`workflow("${name}")'s resumeAfter`, rest);
  V.checkTriggers(name, options.triggers ?? []);
  const asks = checkAskKinds(name, options.asks);
  return {
    name,
    version: options.version,
    payload: options.payload,
    returns: options.returns ?? ANY_JSON,
    resumeAfter: options.resumeAfter ?? DEFAULT_RESUME_AFTER,
    triggers: options.triggers ?? [],
    asks,
    concurrency: options.concurrency,
    onEnd:
      options.onEnd === undefined
        ? undefined
        : (payload, end) => options.onEnd(payload, end).pipe(Effect.asVoid, Effect.mapError(text)),
    body,
  };
};

// ---- an agent at work (`workflowAgent.ts`); the server starts, watches and stops
// the turns, and keeps what each action of the step found

const CORRECTIONS = 2;
const AGENT_OPTIONS = [
  "brief",
  "returns",
  "model",
  "project",
  "environment",
  "thread",
  "issue",
  "timeout",
  "quiet",
  "title",
  "workspace",
  "runtimeMode",
  "interactionMode",
];
// What only shapes a new thread: a continued one keeps its project, machine, model and modes.
const NEW_THREAD_OPTIONS = [
  "project",
  "environment",
  "model",
  "title",
  "workspace",
  "runtimeMode",
  "interactionMode",
];

/** A kept action of an agent step. A failure pauses the run at the step, as a step's does. */
const agentAction = (run, name, action, execute) =>
  activity(
    run,
    action,
    execute.pipe(
      Effect.catchCause((cause) =>
        Cause.hasInterruptsOnly(cause)
          ? Effect.failCause(cause)
          : Effect.fail(new StepFailed(name, text(Cause.squash(cause)))),
      ),
      Effect.tapError((error) => ask(run, "step.failed", { name, reason: error.reason })),
    ),
  ).pipe(Effect.ensuring(Effect.sync(() => endIfCancelled(run))));

/** Pauses the run the first time it is reached; resuming reaches it again, and goes on. */
const pausedOnce = (run, name, action, mark, reason) =>
  activity(
    run,
    action,
    ask(run, "agent.once", { name, action, mark, reason }).pipe(
      Effect.flatMap(({ paused }) =>
        paused ? Effect.fail(new StepFailed(name, reason)) : Effect.void,
      ),
    ),
  );

const agentAttempt = (name, options, onFailure) => {
  V.checkOptions(`agent("${name}")`, options, AGENT_OPTIONS);
  if (options.thread !== undefined) {
    const shaping = NEW_THREAD_OPTIONS.filter((key) => options[key] !== undefined);
    if (shaping.length > 0) {
      return Effect.die(
        new Error(
          `agent("${name}") continues \`thread\`, which keeps how it started. Drop ${shaping.map((key) => `\`${key}\``).join(", ")}.`,
        ),
      );
    }
  }
  return Effect.gen(function* () {
    const run = yield* claim(name);
    const outputSchema =
      options.returns === undefined ? undefined : jsonSchemaOf(options.returns, true);
    const decodeOutput =
      options.returns === undefined
        ? undefined
        : Schema.decodeEffect(Schema.toCodecJson(options.returns));
    const millisOf = (duration) => {
      if (duration === undefined) return undefined;
      const millis = Duration.toMillis(Duration.fromInputUnsafe(duration));
      return Number.isFinite(millis) ? millis : undefined;
    };
    // Only a turn asked for a result can owe one from a later turn.
    const quietMs = outputSchema === undefined ? undefined : millisOf(options.quiet);
    const timeoutMs = millisOf(options.timeout);
    const threadOf = (turn) => ({
      threadId: turn.threadId,
      ...(turn.environment === undefined ? {} : { environment: turn.environment }),
    });
    const start = (action, key, prompt, thread) =>
      ask(run, "agent.start", {
        action,
        name,
        key,
        onFailure,
        workflow: run.workflow,
        title: options.title ?? `${run.workflow}: ${name}`,
        prompt,
        outputSchema,
        model: options.model,
        project: options.project,
        issue: options.issue,
        environment: thread === undefined ? options.environment : thread.environment,
        thread: thread?.threadId,
        // Only the step's own `thread` is refused these; a correction on the thread it made is not.
        ...(thread === undefined || thread === options.thread
          ? {
              workspace: options.workspace,
              runtimeMode: options.runtimeMode,
              interactionMode: options.interactionMode,
            }
          : {}),
      }).pipe(
        // No machine, no project, no thread: a step that takes failure as an answer has it.
        Effect.flatMap((turn) =>
          turn.failed !== undefined && onFailure === "pause"
            ? Effect.die(new Error(turn.failed))
            : Effect.succeed(turn),
        ),
      );
    /** The turn's result. The server watches the turn and ends this wait once it ends. */
    const ended = (turn, startedAt, round, correction) =>
      Effect.gen(function* () {
        const watch = {
          step: name,
          turn: { ...threadOf(turn), turnId: turn.turnId },
          startedAt,
          timeoutMs,
          quietMs,
          owesOutput: outputSchema !== undefined,
          onFailure,
        };
        const first = `agent/${name}/${round}/result/${correction}`;
        for (let lost = 0; ; lost++) {
          const action = lost === 0 ? first : `${first}/again/${lost}`;
          const end = yield* agentAction(
            run,
            name,
            action,
            ask(run, "agent.await", { name, action, watch }),
          );
          if (end.result !== undefined) return end.result;
          yield* pausedOnce(run, name, `${action}/lost`, `${action}/lost`, end.lost);
        }
      });
    const done = (round, produced, said) => {
      const action = `agent/${name}/${round}/done`;
      return activity(
        run,
        action,
        ask(run, "agent.done", { name, action, value: produced, said }),
      );
    };

    for (let round = 0; ; round++) {
      const started = `agent/${name}/${round}/start`;
      let turn = yield* agentAction(
        run,
        name,
        started,
        Effect.andThen(
          ask(run, "agent.begin", { name }),
          start(started, `${round}`, options.brief, options.thread),
        ),
      );
      // Counted from the step's first turn, so corrections do not buy more time.
      const startedAt = turn.startedAt;
      let problem =
        turn.failed === undefined ? "" : `the agent could not be started: ${turn.failed}`;
      let stopped = false;
      let died = false;
      for (let correction = 0; turn.failed === undefined; correction++) {
        const result = yield* ended(turn, startedAt, round, correction);
        if (result.ending !== "completed") {
          stopped = result.ending === "stopped";
          died = result.ending === "failed";
          problem = `the agent's turn was ${stopped ? "stopped" : "cut short"}: ${result.detail}`;
          break;
        }
        if (decodeOutput === undefined) {
          yield* done(round, result.reply);
          return { outcome: "done", value: result.reply, thread: threadOf(turn) };
        }
        // What the submitted result got wrong; undefined when nothing was submitted.
        let misfit;
        if (result.output !== undefined) {
          const decoded = yield* Effect.exit(decodeOutput(result.output));
          if (decoded._tag === "Success") {
            yield* done(round, result.output, result.reply);
            return { outcome: "done", value: decoded.value, thread: threadOf(turn) };
          }
          misfit = text(Cause.squash(decoded.cause));
        }
        problem =
          misfit === undefined
            ? "the agent did not return a result: its turn ended with none accepted"
            : `the agent's result did not fit: ${misfit}`;
        if (correction >= CORRECTIONS) break;
        // Back to the same thread: it has the context and only owes the result.
        const action = `agent/${name}/${round}/correct/${correction}`;
        const corrected = yield* agentAction(
          run,
          name,
          action,
          start(
            action,
            `${round}/correct/${correction}`,
            misfit === undefined
              ? "Your turn ended without an accepted result. Do not redo the work: call `t3_submit_output` now with the result of what you did."
              : `The result you submitted does not fit: ${misfit}\nDo not redo the work: call \`t3_submit_output\` again with a corrected result.`,
            threadOf(turn),
          ),
        );
        if (corrected.failed !== undefined) {
          problem = `${problem}, and it could not be asked again: ${corrected.failed}`;
          break;
        }
        turn = corrected;
      }
      // The turn may only be out of sight, not dead: it is stopped before another does its work
      // again. A stop that does not get through pauses the run, or gives up a step that returns.
      let lingers = false;
      if (died && turn.failed === undefined) {
        const action = `agent/${name}/${round}/stop`;
        lingers = !(yield* agentAction(
          run,
          name,
          action,
          ask(run, "agent.stop", {
            action,
            onFailure,
            threadId: turn.threadId,
            turnId: turn.turnId,
            environment: turn.environment,
          }).pipe(
            Effect.flatMap((reply) =>
              reply.failed === undefined
                ? Effect.succeed(reply.stopped)
                : Effect.die(new Error(reply.failed)),
            ),
          ),
        ));
        if (lingers) problem = `${problem}; its turn could not be stopped`;
      }
      // A turn that died is not the job's fault the first time: once more. Anything else is not
      // tried again behind a person's back: one they stopped, one that never started, or one
      // that did its work and would not give its result, which may have acted.
      if (round % 2 === 0 && died && !lingers) continue;
      if (onFailure === "return") {
        const action = `agent/${name}/${round}/failed`;
        yield* activity(
          run,
          action,
          ask(run, "agent.failed", { name, action, reason: problem }),
        );
        return {
          outcome: "failed",
          reason: problem,
          ...(turn.failed === undefined ? { thread: threadOf(turn) } : {}),
        };
      }
      // Resuming starts the agent's job again from the top, which is a person's call.
      yield* pausedOnce(
        run,
        name,
        `agent/${name}/${round}/pause`,
        `${name}/pause/${round}`,
        problem,
      );
    }
  });
};

/** An agent doing one job in a thread a person can open. */
const agent = Object.assign(
  (name, options) =>
    Effect.orDie(agentAttempt(name, options, "pause")).pipe(
      Effect.map(({ value, thread }) => ({ value, thread })),
    ),
  { try: (name, options) => Effect.orDie(agentAttempt(name, options, "return")) },
);

const t3 = {
  daily: V.daily,
  every: V.every,
  webhook: V.webhook,
  Tick: V.Tick,
  WebhookRequest: V.WebhookRequest,
  issues,
  pullRequests,
  Issue: Schema.Json,
  IssueDetail: Schema.Json,
  PullRequest: Schema.Json,
  PullRequestStanding,
  step,
  sleep,
  wait,
  invoke,
  within,
  stop,
  skip,
  title,
  tags,
  subject,
  agent,
  ask: askPerson,
  signal,
  signalAll,
  start,
  cancel,
  runs,
  withdraw,
  store,
};

// ---- loading a file (`WorkflowRuntime.ts`)

const LOAD_DEADLINE_MS = 20_000;
const evaluating = new NodeAsyncHooks.AsyncLocalStorage();
const required = NodeModule.createRequire(import.meta.url);
/** The local files each load imported or failed to find, by its `?n`. */
const importsOf = new Map();
/** How Node loaded the file of each load, by its `?n`. */
const formatOf = new Map();

// A load's `?n` reaches only the file itself, so a file it imports would keep its
// first version. Packages keep theirs.
NodeModule.registerHooks?.({
  resolve(specifier, context, next) {
    const load = context.parentURL?.startsWith("file:")
      ? /\?\d+$/.exec(context.parentURL)?.[0]
      : undefined;
    let resolved;
    try {
      resolved = next(specifier, context);
    } catch (error) {
      if (load !== undefined && /^\.{0,2}\//.test(specifier)) {
        importsOf.get(load)?.add(NodeURL.fileURLToPath(new URL(specifier, context.parentURL)));
      }
      throw error;
    }
    if (
      load === undefined ||
      !resolved.url.startsWith("file:") ||
      resolved.url.includes("?") ||
      resolved.url.includes("/node_modules/")
    ) {
      return resolved;
    }
    importsOf.get(load)?.add(NodeURL.fileURLToPath(resolved.url));
    return { ...resolved, url: resolved.url + load };
  },
  load(url, context, next) {
    const loaded = next(url, context);
    const load = /\?\d+$/.exec(url)?.[0];
    // The file itself comes first, then what it imports.
    if (importsOf.has(load) && !formatOf.has(load)) formatOf.set(load, loaded.format);
    return loaded;
  },
});

/** A file with no `import` or `export` loads as CommonJS, which Node keeps by path. */
const forget = (file) => {
  delete required.cache[file];
  try {
    delete required.cache[NodeFS.realpathSync(file)];
  } catch {
    // Gone already.
  }
};

const isDefinition = (value) =>
  typeof value === "object" &&
  value !== null &&
  typeof value.name === "string" &&
  typeof value.version === "number" &&
  typeof value.body === "function" &&
  Array.isArray(value.triggers) &&
  Array.isArray(value.resumeAfter) &&
  typeof value.asks === "object" &&
  value.asks !== null;

const evaluate = async (url, evaluation) => {
  const workflow = (...input) => {
    const current = evaluating.getStore();
    if (current === undefined || !current.open) {
      throw new Error(
        "T3.workflow was called after its file finished loading. Call it at the top of the file.",
      );
    }
    const definition = defineWorkflow(...input);
    current.registered.push(definition);
    return definition;
  };
  Object.assign(globalThis, {
    T3: { ...t3, workflow },
    Effect,
    Schema,
    Option,
    Duration,
    Schedule,
  });
  const loaded = await evaluating.run(evaluation, () => import(url));
  // Upstream looks for the name `module.exports`, which Node has given only since 23.
  const commonJs = formatOf.get(/\?\d+$/.exec(url)?.[0])?.startsWith("commonjs") === true;
  const exported =
    commonJs &&
    typeof loaded.default === "object" &&
    loaded.default !== null &&
    !Array.isArray(loaded.default) &&
    Object.keys(loaded.default).length === 0
      ? undefined
      : loaded.default;
  const listed =
    exported === undefined
      ? []
      : Array.isArray(exported)
        ? exported
        : isDefinition(exported)
          ? [exported]
          : undefined;
  if (listed === undefined) {
    throw new Error(
      "The default export is not a workflow or a list of them. Call T3.workflow(…), or export what it returned.",
    );
  }
  return [...new Set([...evaluation.registered, ...listed])];
};

const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/** What starts a run by itself, in words (`WorkflowEngine.ts`, `triggerText`). */
const triggerText = (trigger) => {
  if (trigger.kind === "webhook") return `webhook ${trigger.name}`;
  if (trigger.kind !== "schedule") {
    return `new ${trigger.kind === "issues" ? "issues" : "pull requests"} in ${trigger.project}`;
  }
  if (trigger.schedule.type === "interval") {
    return `every ${Duration.format(Duration.millis(trigger.schedule.everyMs))}`;
  }
  const days = [...new Set(trigger.schedule.weekdays)].toSorted();
  return `daily at ${trigger.schedule.timeOfDay}${
    days.length > 0 && days.length < 7
      ? ` on ${days.map((day) => WEEKDAYS[day] ?? day).join(", ")}`
      : ""
  }`;
};

const summaryOf = (definition) => ({
  name: definition.name,
  version: definition.version,
  concurrency: definition.concurrency ?? null,
  resumeAfterMs: definition.resumeAfter.map((rest) =>
    Duration.toMillis(V.durationOf("resumeAfter", rest)),
  ),
  onEnd: definition.onEnd !== undefined,
  asks: Object.entries(definition.asks),
  triggers: definition.triggers.map((trigger) => ({
    kind: trigger.kind,
    text: triggerText(trigger),
    id: trigger.id,
    name: trigger.name,
    schedule: trigger.schedule,
    project: trigger.project,
    labels: trigger.labels,
    query: trigger.query,
  })),
});

/** The definitions of each load, by its number. */
const loads = new Map();

/** The problem `error` is, with the line of the file it points at when it names one. */
const problemOf = (error, file) => {
  const stack = error instanceof Error ? (error.stack ?? "") : "";
  const name = NodePath.basename(file);
  const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = new RegExp(`(?:^|[\\\\/])${escaped}(?:\\?\\d+)?:(\\d+)`).exec(stack);
  return { message: text(error), line: match === null ? null : Number(match[1]) };
};

const load = async ({ file, load: number }) => {
  const url = NodeURL.pathToFileURL(file).href + `?${number}`;
  const imports = new Set();
  const evaluation = { registered: [], open: true };
  let timer;
  forget(file);
  importsOf.set(`?${number}`, imports);
  try {
    const late = new Promise((resolve) => {
      timer = setTimeout(resolve, LOAD_DEADLINE_MS, undefined);
    });
    const definitions = await Promise.race([evaluate(url, evaluation), late]);
    if (definitions === undefined) {
      return {
        problem: {
          message: `It did not finish loading within ${LOAD_DEADLINE_MS / 1000} seconds. Something at the top of the file waits for good.`,
          line: null,
        },
        imports: [...imports],
      };
    }
    if (!definitions.every(isDefinition)) {
      return {
        problem: {
          message:
            "Something it exports is not a workflow. Export only what `T3.workflow` returned.",
          line: null,
        },
        imports: [...imports],
      };
    }
    loads.set(number, definitions);
    return { definitions: definitions.map(summaryOf), imports: [...imports] };
  } catch (error) {
    return { problem: problemOf(error, file), imports: [...imports] };
  } finally {
    clearTimeout(timer);
    evaluation.open = false;
    importsOf.delete(`?${number}`);
    formatOf.delete(`?${number}`);
    forget(file);
  }
};

// ---- running a body (`workflow.ts`, `layerDefinition`)

const definitionOf = ({ load: number, name }) => {
  const found = loads.get(number)?.find((definition) => definition.name === name);
  if (found === undefined) throw new Error("unknown load");
  return found;
};

const contextOf = (definition, runId) => ({
  runId,
  workflow: definition.name,
  names: new Set(),
  /** The steps running now. */
  steps: 0,
  cancelled: false,
});

/** What a run without `returns` returns, read as `JSON.stringify` reads it. */
const untypedResult = (value) => {
  const where = notJson(value, "the run's result", false);
  if (where !== undefined) return Effect.die(new Error(`The run's result is not JSON: ${where}.`));
  return Effect.succeed(value === undefined ? null : JSON.parse(JSON.stringify(value)));
};

const typedResult = (returns, value) =>
  Schema.encodeUnknownEffect(Schema.toCodecJson(returns))(value).pipe(
    Effect.catch((error) =>
      Effect.die(
        new Error(
          `The run's result does not fit its returns: ${encodeFailure("the run's result", error, value)}`,
        ),
      ),
    ),
  );

const bodyOf = (definition, runId, input) =>
  Effect.gen(function* () {
    const payload = yield* Effect.orDie(
      Schema.decodeEffect(Schema.toCodecJson(definition.payload))(input),
    );
    const body = Effect.suspend(() => definition.body(payload, { id: runId }));
    return yield* (
      definition.concurrency === undefined
        ? body
        : holding(
            `${PLACE_PREFIX}${definition.name}`,
            definition.name,
            definition.concurrency,
            body,
            true,
          )
    ).pipe(
      Effect.flatMap((value) =>
        definition.returns === ANY_JSON
          ? untypedResult(value)
          : typedResult(definition.returns, value),
      ),
      Effect.map((value) => ({ outcome: "completed", value: value ?? null })),
      Effect.catchTag("WorkflowStop", (stopped) =>
        Effect.succeed({
          outcome: stopped.skipped === true ? "skipped" : "stopped",
          value: null,
          reason: String(stopped.reason),
        }),
      ),
      // A step like any other: a cleanup that fails pauses the run, and resuming tries it again.
      Effect.tap((ended) =>
        definition.onEnd === undefined
          ? Effect.void
          : stepAs(
              claim(END_STEP, true),
              END_STEP,
              // A cleanup is safe to run again, and has nobody else to try it.
              { returns: Schema.Void, retry: END_RETRY },
              definition.onEnd(payload, {
                id: runId,
                outcome: ended.outcome,
                reason: ended.reason,
              }),
            ),
      ),
    );
  });

/** The bodies under way, by run. */
const running = new Map();

/** Runs `effect` as the pass `context` of a run, until it ends or is interrupted. */
const fiberOf = (context, effect) =>
  new Promise((resolve) => {
    const fiber = Effect.runFork(Effect.provideService(effect, RunContext, context));
    const held = { fiber, context };
    running.set(context.runId, held);
    void Effect.runPromise(Fiber.await(fiber)).then((exit) => {
      if (running.get(context.runId) === held) running.delete(context.runId);
      if (exit._tag === "Success") resolve(exit.value);
      else if (Cause.hasInterruptsOnly(exit.cause)) resolve({ interrupted: true });
      else resolve({ broke: text(Cause.squash(exit.cause)) });
    });
  });

const runOperations = {
  /** One pass over a body, which replays what is journaled and goes on from there. */
  run: (request) => {
    const definition = definitionOf(request);
    return fiberOf(
      contextOf(definition, request.run),
      bodyOf(definition, request.run, request.input),
    );
  },
  /** The cleanup of a cancelled run, whose body is gone. */
  end: (request) => {
    const definition = definitionOf(request);
    const context = contextOf(definition, request.run);
    const cleanup = Effect.gen(function* () {
      const payload = yield* Schema.decodeEffect(Schema.toCodecJson(definition.payload))(
        request.input,
      );
      yield* inStepContext(
        context,
        END_STEP,
        definition.onEnd(payload, {
          id: request.run,
          outcome: "cancelled",
          reason: request.reason ?? undefined,
        }),
      );
    }).pipe(Effect.as({ done: true }));
    return fiberOf(context, cleanup);
  },
  /**
   * A cancelled run: a step under way goes on to its end, and the server refuses
   * whatever the body asks after it. A body between steps is ended.
   */
  cancel: async ({ run }) => {
    const held = running.get(run);
    if (held !== undefined) {
      held.context.cancelled = true;
      endIfCancelled(held.context);
    }
    return null;
  },
  /**
   * Has the pass of a run end. A step under way ends first, so this does not wait: the pass
   * answers when it has unwound.
   */
  interrupt: async ({ run }) => {
    const held = running.get(run);
    if (held !== undefined) Effect.runFork(Fiber.interrupt(held.fiber));
    return null;
  },
  /** The payload of a new run as it is kept, or why it does not fit. */
  validate: async (request) => {
    const definition = definitionOf(request);
    const exit = await Effect.runPromiseExit(
      Schema.encodeUnknownEffect(Schema.toCodecJson(definition.payload))(request.input),
    );
    return exit._tag === "Success"
      ? { encoded: exit.value ?? null }
      : {
          problem: `The payload does not fit workflow ${definition.name}: ${text(Cause.squash(exit.cause))}`,
        };
  },
  /** The key a webhook trigger reads from a request, when the workflow says one. */
  hook_key: async (request) => {
    const definition = definitionOf(request);
    const trigger = definition.triggers.find(
      (candidate) => candidate.kind === "webhook" && candidate.name === request.trigger,
    );
    try {
      const key = trigger?.key?.(request.request);
      return { key: key === undefined ? null : String(key) };
    } catch (error) {
      return {
        problem: `The key of hook ${request.trigger} could not be read from the request: ${text(error)}`,
      };
    }
  },
};

const operations = {
  load,
  /** Loads nothing keeps are let go. */
  keep: async ({ loads: kept }) => {
    for (const number of [...loads.keys()]) if (!kept.includes(number)) loads.delete(number);
    return null;
  },
};

// ---- the requests: one JSON text a line, on descriptor 3

// Files load one at a time: the globals are the whole process's.
let queue = Promise.resolve();
/** The requests not answered yet, with what each asks. */
const asking = new Map();
let lost = false;

const receive = (line) => {
  if (lost) return;
  let request;
  try {
    request = JSON.parse(line);
  } catch (error) {
    unreadable(line, `The workflow host could not read a message from the server: ${text(error)}`);
    return;
  }
  if (request.reply !== undefined) {
    const answer = calls.get(request.reply);
    calls.delete(request.reply);
    answer?.(request);
    return;
  }
  asking.set(request.id, request.op);
  const answer = async (operation) => {
    let reply;
    try {
      reply = { id: request.id, ok: await operation(request) };
    } catch (error) {
      reply = { id: request.id, error: text(error) };
    }
    asking.delete(request.id);
    send(reply);
  };
  // Bodies run beside each other and beside a load, which may wait for seconds.
  if (Object.hasOwn(runOperations, request.op)) void answer(runOperations[request.op]);
  else queue = queue.then(() => answer(operations[request.op]));
};

/** A pass breaks with the reason, which pauses its run; anything else is refused with it. */
const refuse = (id, op, why) =>
  send(op === "run" || op === "end" ? { id, ok: { broke: why } } : { id, error: why });

/** A line that does not parse must not leave anyone waiting for what it said. */
const unreadable = (line, why) => {
  console.error(why);
  const reply = /^\{"reply":(\d+),/.exec(line);
  if (reply !== null) {
    const call = Number(reply[1]);
    calls.get(call)?.({ error: why });
    calls.delete(call);
    return;
  }
  const request = /"id":(\d+),"op":"(\w+)"\}$/.exec(line);
  if (request !== null) return refuse(Number(request[1]), request[2], why);
  // Whose it was is unknown: all that wait are told, and the end of this process tells whoever
  // asked what was never read.
  lost = true;
  for (const [id, op] of asking) refuse(id, op, why);
  stdoutWrite("", () => process.exit(1));
};

// A line ends at a newline byte and nowhere else: `node:readline` also ends one at U+2028 and
// U+2029, which JSON text may hold. A chunk may end inside a character, so bytes are put together
// before they are read as text.
let pieces = [];
new NodeNet.Socket({ fd: 3, readable: true, writable: false })
  .on("data", (chunk) => {
    let start = 0;
    for (let end = chunk.indexOf(10); end !== -1; end = chunk.indexOf(10, start)) {
      pieces.push(chunk.subarray(start, end));
      const line = Buffer.concat(pieces).toString("utf8");
      pieces = [];
      start = end + 1;
      receive(line);
    }
    if (start < chunk.length) pieces.push(chunk.subarray(start));
  })
  // The server is gone: nothing may run on without it.
  .on("close", () => process.exit(0));

process.on("uncaughtException", (error) => console.error("uncaught in a workflow:", error));
process.on("unhandledRejection", (error) => console.error("unhandled in a workflow:", error));

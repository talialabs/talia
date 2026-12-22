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
import * as NodeReadline from "node:readline";
import * as NodeURL from "node:url";

import * as V from "./vendor.mjs";

const { Cause, Context, Duration, Effect, Fiber, Option, Schedule, Schema } = V;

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
    ),
  ).pipe(Effect.flatMap((json) => Effect.orDie(decode(json))));
};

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
        () => Effect.suspend(() => code),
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

const subject = (value, ...rest) => {
  if (rest.length > 0) {
    throw new Error("subject takes only what the run is about, and no step name.");
  }
  if (typeof value !== "string") {
    if (typeof value !== "object" || value === null || Array.isArray(value)) {
      throw new Error(`subject takes ${SUBJECT_EXAMPLE}.`);
    }
    throw new Error("subject takes only a web address on this server yet.");
  }
  if (!URL.canParse(value) || !/^https?:$/.test(new URL(value).protocol)) {
    throw new Error(`subject takes ${SUBJECT_EXAMPLE}; "${value}" is not a web address.`);
  }
  return numbered("subject", "subject", { url: value });
};

const stop = (reason) => Effect.fail(new WorkflowStop(reason));
const skip = (reason) => Effect.fail(new WorkflowStop(reason, true));

// ---- what a workflow file is handed (`api.ts`)

const notYet = (name) => () => {
  throw new Error(`T3.${name} is not built on this server yet.`);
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

const t3 = {
  daily: V.daily,
  every: V.every,
  webhook: V.webhook,
  Tick: V.Tick,
  WebhookRequest: V.WebhookRequest,
  issues: { opened: V.issuesOpened },
  pullRequests: { opened: V.pullRequestsOpened },
  Issue: Schema.Json,
  IssueDetail: Schema.Json,
  PullRequest: Schema.Json,
  PullRequestStanding: Schema.Json,
  step,
  sleep: notYet("sleep"),
  wait: notYet("wait"),
  invoke: notYet("invoke"),
  within: notYet("within"),
  stop,
  skip,
  title,
  tags,
  subject,
  agent: notYet("agent"),
  ask: notYet("ask"),
  signal: notYet("signal"),
  signalAll: notYet("signalAll"),
  start: notYet("start"),
  cancel: notYet("cancel"),
  runs: notYet("runs"),
  withdraw: notYet("withdraw"),
  store: {},
};

// ---- loading a file (`WorkflowRuntime.ts`)

const LOAD_DEADLINE_MS = 20_000;
const evaluating = new NodeAsyncHooks.AsyncLocalStorage();
const required = NodeModule.createRequire(import.meta.url);
/** The local files each load imported or failed to find, by its `?n`. */
const importsOf = new Map();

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
  const commonJs = "module.exports" in loaded;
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
    if (definition.concurrency !== undefined) {
      return yield* Effect.die(new Error("concurrency is not built on this server yet."));
    }
    return yield* Effect.suspend(() => definition.body(payload, { id: runId })).pipe(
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
    const cleanup = Effect.gen(function* () {
      const payload = yield* Schema.decodeEffect(Schema.toCodecJson(definition.payload))(
        request.input,
      );
      yield* definition.onEnd(payload, {
        id: request.run,
        outcome: "cancelled",
        reason: request.reason ?? undefined,
      });
    }).pipe(Effect.as({ done: true }));
    return fiberOf(contextOf(definition, request.run), cleanup);
  },
  /**
   * A cancelled run: a step under way goes on to its end, and the server refuses
   * whatever the body asks after it. A body between steps is ended.
   */
  cancel: async ({ run }) => {
    const held = running.get(run);
    if (held !== undefined && held.context.steps === 0) Effect.runFork(Fiber.interrupt(held.fiber));
    return null;
  },
  /** Ends the pass of a run and waits until it has unwound. */
  interrupt: async ({ run }) => {
    const held = running.get(run);
    if (held !== undefined) await Effect.runPromise(Fiber.interrupt(held.fiber));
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

// Files load one at a time: the globals are the whole process's.
let queue = Promise.resolve();
NodeReadline.createInterface({
  input: new NodeNet.Socket({ fd: 3, readable: true, writable: false }),
  crlfDelay: Infinity,
})
  .on("line", (line) => {
    const request = JSON.parse(line);
    if (request.reply !== undefined) {
      const answer = calls.get(request.reply);
      calls.delete(request.reply);
      answer?.(request);
      return;
    }
    const answer = async (operation) => {
      try {
        send({ id: request.id, ok: await operation(request) });
      } catch (error) {
        send({ id: request.id, error: text(error) });
      }
    };
    // Bodies run beside each other and beside a load, which may wait for seconds.
    if (Object.hasOwn(runOperations, request.op)) void answer(runOperations[request.op]);
    else queue = queue.then(() => answer(operations[request.op]));
  })
  // The server is gone: nothing may run on without it.
  .on("close", () => process.exit(0));

process.on("uncaughtException", (error) => console.error("uncaught in a workflow:", error));
process.on("unhandledRejection", (error) => console.error("unhandled in a workflow:", error));

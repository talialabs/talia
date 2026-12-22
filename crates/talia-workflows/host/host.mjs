// talia's workflow host. SECURITY: this process runs the workflow definition
// files, which are programs, with the rights of the server's user. Only
// `src/exec.rs` starts it, and only on files of the workflows folder.
//
// The server sends one JSON request per line on stdin. An answer is one line on
// stdout that starts with the marker given as the first argument; whatever else
// a workflow or a program it starts prints there is the server's to log.
import * as NodeAsyncHooks from "node:async_hooks";
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import * as NodeReadline from "node:readline";
import * as NodeURL from "node:url";

import * as V from "./vendor.mjs";

const { Duration, Effect, Option, Schedule, Schema } = V;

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

const stepApi = Object.assign(notYet("step"), { try: notYet("step.try") });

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
  step: stepApi,
  sleep: notYet("sleep"),
  wait: notYet("wait"),
  invoke: notYet("invoke"),
  within: notYet("within"),
  stop: notYet("stop"),
  skip: notYet("skip"),
  title: notYet("title"),
  tags: notYet("tags"),
  subject: notYet("subject"),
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
NodeReadline.createInterface({ input: process.stdin, crlfDelay: Infinity })
  .on("line", (line) => {
    const request = JSON.parse(line);
    queue = queue.then(async () => {
      try {
        send({ id: request.id, ok: await operations[request.op](request) });
      } catch (error) {
        send({ id: request.id, error: text(error) });
      }
    });
  })
  // The server is gone: nothing may run on without it.
  .on("close", () => process.exit(0));

process.on("uncaughtException", (error) => console.error("uncaught in a workflow:", error));
process.on("unhandledRejection", (error) => console.error("unhandled in a workflow:", error));

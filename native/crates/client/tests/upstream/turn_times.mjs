// Writes expected/turn_times.json from the web app's own timeline, for made-up threads: the words of
// the lines that fold a turn away when the turn is not the latest (as an older page brings it), and
// where a message sent while the agent works stands among the others.
// Needs `. scripts/upstream-env.sh`, then `node turn_times.mjs`.
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;

const scratch = mkdtempSync(join(tmpdir(), "talia-turn-times-"));
const archive = join(scratch, "web.tar");
execFileSync("git", ["-C", upstream, "archive", `--output=${archive}`, WEB, "apps/web/src", "packages"]);
execFileSync("tar", ["-xf", archive, "-C", scratch]);
symlinkSync(join(upstream, "apps/web/node_modules"), join(scratch, "node_modules"));

const store = join(upstream, "node_modules/.pnpm");
const newest = (name) =>
  readdirSync(store)
    .filter((found) => found.startsWith(`${name}@`))
    .sort()
    .at(-1);
const esbuild = await import(join(store, newest("esbuild"), "node_modules/esbuild/lib/main.js"));

/** The words as they are written: translating them is not this app's to do. */
const GT = `
export const msg = (first, ...rest) => {
  if (typeof first === "string") return first;
  if (Array.isArray(first)) return String.raw({ raw: first }, ...rest.map((value) => String(Object.values(Object(value))[0] ?? value)));
  return (strings, ...values) => String.raw({ raw: strings }, ...values.map((value) => String(Object.values(value)[0])));
};
export const mSource = (message) => message;
export const isMsg = () => false;
export const getMessages = () => mSource;
export const useMessages = () => mSource;
export const useGT = () => mSource;
export const plural = () => "";
export const derive = (value) => value;
export const T = () => null;
export const Var = () => null;
export const Plural = () => null;
export const part = () => "";
export const select = () => "";
export const useLocale = () => "en";
export const setLocale = () => {};
export const decodeMsg = (value) => value;
export const useDefaultLocale = () => "en";
export const t = mSource;
`;

const file = (path) =>
  [path, `${path}.ts`, `${path}.tsx`, join(path, "index.ts")].find(
    (found) => existsSync(found) && !found.endsWith("/") && !readdirSafe(found),
  );
function readdirSafe(path) {
  try {
    readdirSync(path);
    return true;
  } catch {
    return false;
  }
}

const sources = {
  name: "sources",
  setup(build) {
    // The coloring of words is not installed in the pinned checkout, and no row's words need it.
    build.onResolve({ filter: /^@pierre\/words/ }, (args) => ({ path: args.path, namespace: "none" }));
    build.onLoad({ filter: /.*/, namespace: "none" }, () => ({ contents: "module.exports = {};", loader: "js" }));
    // What a browser loads as a file is nothing to the search.
    build.onResolve({ filter: /\?(url|raw|worker.*|inline)$/ }, (args) => ({
      path: args.path,
      namespace: "file-stub",
    }));
    build.onLoad({ filter: /.*/, namespace: "file-stub" }, () => ({
      contents: 'export default "";',
      loader: "js",
    }));
    build.onResolve({ filter: /^gt-(react|i18n)$/ }, () => ({ path: "gt", namespace: "stub" }));
    build.onLoad({ filter: /.*/, namespace: "stub" }, () => ({ contents: GT, loader: "js" }));
    build.onResolve({ filter: /^~\/(branding|env)$/ }, (args) => ({
      path: args.path,
      namespace: "flags",
    }));
    build.onLoad({ filter: /.*/, namespace: "flags" }, () => ({
      contents: "export const HOSTED_APP_CHANNEL = null; export const isElectron = true;",
      loader: "js",
    }));
    build.onResolve({ filter: /^~\// }, (args) => ({
      path: file(join(scratch, "apps/web/src", args.path.slice(2))),
    }));
    build.onResolve({ filter: /^@t3tools\// }, (args) => {
      const [, name, ...rest] = args.path.split("/");
      const root = join(scratch, "packages", name);
      const exported = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).exports;
      const key = rest.length ? `./${rest.join("/")}` : ".";
      let target = exported[key];
      if (target === undefined) {
        const [pattern, to] = Object.entries(exported).find(
          ([one]) => one.includes("*") && key.startsWith(one.split("*")[0]),
        );
        const held = key.slice(pattern.split("*")[0].length);
        target = JSON.parse(JSON.stringify(to).replaceAll("*", held));
      }
      while (typeof target !== "string") target = target.import ?? target.default ?? target.types;
      return { path: join(root, target) };
    });
  },
};

const entry = join(scratch, "entry.ts");
writeFileSync(
  entry,
  `export { deriveTimelineEntriesFromVisibleTurnItems } from "./apps/web/src/session-logic";
export { deriveMessagesTimelineRows } from "./apps/web/src/components/chat/MessagesTimeline.logic";
export * as DateTime from "effect/DateTime";
`,
);
const bundle = join(scratch, "rows.mjs");
await esbuild.build({
  entryPoints: [entry],
  outfile: bundle,
  bundle: true,
  platform: "node",
  format: "esm",
  logLevel: "error",
  plugins: [sources],
  nodePaths: [join(upstream, "apps/web/node_modules"), join(store, "node_modules")],
  banner: {
    js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);',
  },
});
Object.defineProperty(globalThis, "navigator", { value: { platform: "Linux x86_64", userAgent: "node", language: "en", languages: ["en"] } });
const web = await import(bundle);

const at = (seconds) => new Date(Date.UTC(2026, 11, 21, 10, 0, 0) + seconds * 1000).toISOString();
let ordinal = 0;
const item = (run, id, type, more) => ({
  id,
  type,
  runId: run,
  nodeId: null,
  ordinal: (ordinal += 1),
  status: "completed",
  ...more,
});
const times = (started, completed, updated = completed) => ({
  startedAt: started === null ? null : at(started),
  completedAt: completed === null ? null : at(completed),
  updatedAt: at(updated),
});
// A message has no start: it was made when it last changed, and an answer goes on changing.
const prompt = (run, seconds, intent = "turn_start", id = `${run}-asked`) =>
  item(run, id, "user_message", {
    messageId: `${id}-message`,
    text: "Count the herons.",
    inputIntent: intent,
    ...times(null, null, seconds),
  });
const answer = (run, started, updated, id = `${run}-answer`) =>
  item(run, id, "assistant_message", {
    messageId: `${id}-message`,
    text: "Seven.",
    streaming: false,
    ...times(started, updated),
  });
const command = (run, id, started, completed, status = "completed") =>
  item(run, id, "command_execution", { input: "ls", status, ...times(started, completed) });

// The turn that is the latest one, so that the one before it is not.
const last = () => [prompt("r2", 100), command("r2", "r2-work", 101, 102), answer("r2", 103, 105)];
const latest = { runId: "r2", status: "completed", startedAt: at(100), completedAt: at(106) };

const SCENARIOS = [
  {
    name: "a turn of an older page: from its message to the end of its reply",
    items: [prompt("r1", 0), command("r1", "r1-work", 2, 2.24), answer("r1", 2.3, 40)],
  },
  {
    name: "work that ends after the reply was made",
    items: [
      prompt("r1", 0),
      command("r1", "r1-work", 2, 3),
      answer("r1", 4, 90),
      command("r1", "r1-late", 30, 31),
    ],
  },
  {
    name: "a message sent into the turn",
    items: [
      prompt("r1", 0),
      command("r1", "r1-work", 2, 3),
      prompt("r1", 20, "steer", "r1-steer"),
      command("r1", "r1-more", 25, 26),
      answer("r1", 27, 65),
    ],
  },
  {
    name: "a page that begins inside the turn",
    items: [command("r1", "r1-work", 2, 3), answer("r1", 9, 14)],
  },
  {
    name: "work that a stop cut short",
    items: [
      prompt("r1", 0),
      command("r1", "r1-work", 2, 3),
      command("r1", "r1-cut", 4, 72, "interrupted"),
    ],
  },
  {
    name: "a run whose own times say otherwise, and which is not the latest",
    items: [prompt("r1", 0), command("r1", "r1-work", 2, 3), answer("r1", 4, 12)],
    run: { startedAt: at(5), completedAt: at(8) },
  },
  {
    name: "the latest turn goes by its run",
    items: [],
  },
];

const date = (value) => (value === null ? null : web.DateTime.makeUnsafe(value));
const entriesOf = (items) =>
  web.deriveTimelineEntriesFromVisibleTurnItems({
    visibleTurnItems: items.map((one, position) => ({
      position,
      visibility: "local",
      sourceThreadId: "t",
      sourceItemId: one.id,
      item: {
        ...one,
        startedAt: date(one.startedAt),
        completedAt: date(one.completedAt),
        updatedAt: date(one.updatedAt),
      },
    })),
    optimisticMessages: [],
  });
const scenarios = SCENARIOS.map(({ name, items, run }) => {
  const rows = web.deriveMessagesTimelineRows({
    timelineEntries: entriesOf([...items, ...last()]),
    latestRun: latest,
    isWorking: false,
    turnDiffSummaries: [],
    supportsConversationRollback: false,
  });
  const folds = rows.filter((row) => row.kind === "turn-fold").map((row) => row.label);
  return { name, older: items, latest: last(), run: run ?? null, folds };
});

// A message sent while the agent works, before and after the agent has read it.
const running = { runId: "r2", status: "running", startedAt: at(100), completedAt: null };
const steers = ["pending", "completed"].map((status) => {
  const items = [
    prompt("r2", 100),
    answer("r2", 101, 102, "r2-first"),
    { ...prompt("r2", 103, "steer", "r2-steer"), status },
    command("r2", "r2-work", 104, null, "running"),
    answer("r2", 105, 106, "r2-second"),
    command("r2", "r2-more", 107, null, "running"),
  ];
  const rows = web.deriveMessagesTimelineRows({
    timelineEntries: entriesOf(items),
    latestRun: running,
    runningRunId: "r2",
    isWorking: true,
    activeTurnStartedAt: at(100),
    turnDiffSummaries: [],
    supportsConversationRollback: false,
  });
  const messages = rows
    .filter((row) => row.kind === "message")
    .map((row) => row.message.id.replace(/-message$/, ""));
  return { steer: status, items, messages, last: rows.at(-1).kind };
});

const here = new URL(".", import.meta.url).pathname;
mkdirSync(join(here, "expected"), { recursive: true });
writeFileSync(
  join(here, "expected/turn_times.json"),
  `${JSON.stringify({ latestRun: latest, scenarios, runningRun: running, steers }, null, 2)}\n`,
);
rmSync(scratch, { recursive: true, force: true });

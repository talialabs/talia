// Upstream's maintenance and talia's on copies of the same home, row for row;
// then talia on what is left: every thread as before, and going on in them.
//
//   scripts/heavy cargo build -p talia-server
//   scripts/heavy cargo build -p talia-log --example prune
//   crates/talia-log/upstream/prove-prune target/debug/talia target/debug/examples/prune
//
// The home is written by upstream's own server with the scripted `claude`: a
// long thread, a fork of it, one that was rewound, an archived one, one with a
// subagent, one deleted, one imported from before version 2 (its old rows are
// put in here), and one whose turn went on when the server stopped.
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, readFileSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";

import { UPSTREAM } from "../../../parity/lib/upstream.mjs";
import { createProject, createThread, eventOf, sendMessage, SHELL, synchronized, threadPayload, turnEnds, watchThread } from "../../../parity/scenarios/shared/flows.mjs";

const run = (name) => import(`../../../parity/lib/run/${name}.mjs`);
const { createRoot, createSandbox, removeRoot } = await run("sandbox");
const { killEverything } = await run("server");
const { runSide } = await run("side");

const [talia, prune, ...flags] = process.argv.slice(2).map((arg) => (arg.startsWith("--") ? arg : resolve(arg)));
const serve = "serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";
const UPSTREAM_SERVER = `node {upstream}/apps/server/src/bin.ts ${serve}`;
const TALIA_SERVER = `'${talia}' ${serve}`;
const TURNS = 12;
const DAY = 86_400_000;

const root = createRoot();
process.on("exit", () => {
  killEverything();
  if (flags.includes("--keep")) console.log(`kept ${root}`);
  else removeRoot(root);
});
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));

let failed = 0;
const check = (what, holds, detail = "") => {
  console.log(`${holds ? "ok  " : "FAIL"}  ${what}${holds || !detail ? "" : `\n      ${String(detail).slice(0, 1500)}`}`);
  if (!holds) failed += 1;
};
const play = async (scenario, sandbox, command) => {
  const side = await runSide({ scenario, sandbox, command, upstream: UPSTREAM });
  if (side.error) {
    if (existsSync(sandbox.serverLog)) console.error(readFileSync(sandbox.serverLog, "utf8").slice(-3000));
    throw new Error(`${scenario.title}: ${side.error.message}`);
  }
  return side;
};
const databaseOf = (sandbox) => join(sandbox.base, "userdata", "statev2.sqlite");
const open = (sandbox, work) => {
  const db = new DatabaseSync(databaseOf(sandbox));
  try {
    return work(db);
  } finally {
    db.close();
  }
};
/** Another place for a server to run, with the project and login of `origin`. */
const copy = (origin, name) => {
  const sandbox = createSandbox(root, name);
  rmSync(sandbox.base, { recursive: true });
  cpSync(origin.base, sandbox.base, { recursive: true });
  // The agents' own sessions lie in the home: each copy goes on with its own.
  cpSync(origin.home, sandbox.home, { recursive: true });
  return sandbox;
};

const fork = (t, name, source, runId) =>
  t.dispatch(`fork ${name}`, {
    type: "thread.fork",
    commandId: t.id(`fork-${name}`),
    createdBy: "user",
    creationSource: "web",
    sourceThreadId: source,
    targetThreadId: t.id(name),
    sourcePoint: { type: "run", runId },
  });
const projection = async (t, threadId) => (await t.call(`look at ${threadId}`, "orchestration.getThreadProjection", { threadId })).value;
const undo = async (t, watched, threadId, ordinal) => {
  const checkpoint = (await projection(t, threadId)).checkpoints.find((entry) => entry.appRunOrdinal === ordinal);
  const from = watched.items.length;
  await t.dispatch(`undo ${threadId} to ${ordinal}`, {
    type: "checkpoint.rollback",
    commandId: t.id(`undo-${threadId}-${ordinal}`),
    threadId,
    scopeId: checkpoint.scopeId,
    checkpointId: checkpoint.id,
    restoreFiles: false,
  });
  await watched.waitFor(
    (item) => watched.items.indexOf(item) >= from && eventOf("run.updated")(item) && item.event.payload.ordinal === ordinal + 1 && item.event.payload.status === "rolled_back",
    "the undone turns",
  );
};
const say = async (t, watched, threadId, name, text) => {
  await sendMessage(t, threadId, name, text);
  const ended = await watched.waitFor(
    (item) =>
      eventOf("run.updated")(item) &&
      item.event.payload.userMessageId === t.id(`message-${name}`) &&
      ["completed", "failed", "cancelled", "interrupted"].includes(item.event.payload.status),
    `the end of ${name}`,
  );
  const items = (await projection(t, threadId)).turnItems.filter((item) => item.runId === ended.event.payload.id);
  return { status: ended.event.payload.status, answer: items.filter((item) => item.type === "assistant_message").map((item) => item.text).join("\n") };
};

/** All but `open` say nothing new when a server starts. */
const QUIET = ["long", "fork", "rewound", "archived", "agent", "imported"];
const home = {
  title: "a home",
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const thread = async (name, texts, then = async () => {}) => {
      const id = await createThread(t, projectId, { name });
      const watched = await watchThread(t, id, name);
      for (const [index, text] of texts.entries()) {
        await sendMessage(t, id, `${name}-${index + 1}`, text);
        await turnEnds(watched, "completed", index + 1);
      }
      await t.settle(1000);
      await then(id, watched);
      await watched.close();
      return id;
    };
    const long = await thread("long", ["The password is heron", ...Array.from({ length: TURNS - 1 }, (_, turn) => `PARITY hello, step ${turn + 2}`)]);
    const { runs } = await projection(t, long);
    await fork(t, "fork", long, runs.find((entry) => entry.ordinal === 4).id);
    const forked = await watchThread(t, t.id("fork"), "fork");
    await say(t, forked, t.id("fork"), "in-fork", "PARITY hello in the fork");
    await forked.close();
    await thread("rewound", ["The password is plum", "PARITY hello two", "PARITY hello three"], (id, watched) => undo(t, watched, id, 1));
    await thread("archived", ["PARITY hello"], (threadId) => t.dispatch("archive", { type: "thread.archive", commandId: t.id("archive"), threadId }));
    await thread("agent", ["PARITY AGENT, look around", "PARITY hello after it"]);
    await thread("imported", ["PARITY hello", "PARITY hello again"]);
    await thread("deleted", ["PARITY hello", "PARITY hello again"], (threadId) => t.dispatch("delete", { type: "thread.delete", commandId: t.id("delete"), threadId }));
    const held = await createThread(t, projectId, { name: "open" });
    const holding = await watchThread(t, held, "open");
    await say(t, holding, held, "before-held", "The password is fig");
    await sendMessage(t, held, "held", "PARITY HOLD the turn");
    await holding.waitFor((item) => eventOf("run.updated")(item) && item.event.payload.ordinal === 2 && item.event.payload.status === "running", "the held turn");
    await t.settle(1000);
  },
};

/** The thread is from before version 2 and was imported; `waits` was not. */
const addOldRows = (db) => {
  const at = new Date().toISOString();
  const event = db.prepare(`INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, stream_version, event_type,
    occurred_at, actor_kind, payload_json, metadata_json, application_event_version) VALUES (?, 'thread', ?, ?, 'thread.message-appended', ?, 'client', '{}', '{}', 1)`);
  const receipt = db.prepare(`INSERT INTO orchestration_command_receipts (command_id, aggregate_kind, aggregate_id, accepted_at,
    result_sequence, status, command_type) VALUES (?, 'thread', ?, ?, 1, 'accepted', 'legacy')`);
  const legacy = db.prepare(`INSERT INTO orchestration_v2_legacy_imports (thread_id, source_updated_at, shell_imported_at,
    transcript_imported_at, imported_message_count) VALUES (?, ?, ?, ?, 0)`);
  for (const [thread, imported] of [["parity-imported", at], ["parity-waits", null]]) {
    for (let n = 0; n < 70; n += 1) {
      event.run(`old:${thread}:${n}`, thread, 100_000 + n, at);
      receipt.run(`old:${thread}:${n}`, thread, at);
    }
    legacy.run(thread, at, at, imported);
  }
};

/** Every row of every table, but for what a search index keeps for itself. */
const rowsOf = (db) => {
  const tables = db.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND sql NOT LIKE 'CREATE VIRTUAL%' ORDER BY name").all();
  return Object.fromEntries(
    tables
      .map((row) => row.name)
      .filter((name) => !/_search_(data|idx|config)|_fts_(data|idx|config)/.test(name))
      .map((name) => [name, db.prepare(`SELECT * FROM "${name}"`).all().map((row) => JSON.stringify(row)).sort()]),
  );
};
const count = (db, sql) => Object.values(db.prepare(sql).get())[0];

/** What a person sees, to the letter: both servers read copies of one home. */
const reading = (shown) => ({
  title: "the threads",
  async run(t) {
    await t.connect();
    // The turn that was cut goes on by itself, in both.
    let open;
    for (let tries = 0; tries < 60; tries += 1) {
      open = await projection(t, t.id("open"));
      if (open.runs.length > 2 && !open.runs.some((entry) => ["queued", "preparing", "starting", "running", "waiting"].includes(entry.status))) break;
      await t.settle(1000);
    }
    shown["the turn that was cut"] = [
      open.runs.map((entry) => entry.status),
      open.turnItems.map((item) => [item.type, item.status, item.text ?? null]),
    ];
    const shell = await t.subscribe("shell", "orchestration.subscribeShell", SHELL);
    await shell.waitFor(synchronized, "synchronized");
    const { snapshot } = shell.items.find((item) => item.kind === "snapshot");
    shown["the list"] = snapshot.threads.filter((thread) => thread.id !== t.id("open"));
    await shell.close();
    const archived = (await t.call("archived", "orchestration.getArchivedShellSnapshot", {})).value;
    shown["the archived threads"] = archived.threads;
    for (const name of QUIET) {
      const threadId = t.id(name);
      const thread = await t.subscribe(`thread ${name}`, "orchestration.subscribeThread", threadPayload(threadId));
      await thread.waitFor(synchronized, "synchronized");
      shown[`the thread ${name}`] = thread.items;
      await thread.close();
      shown[`all of ${name}`] = await projection(t, threadId);
    }
  },
});

const seen = {};
const goOn = {
  title: "going on",
  async run(t) {
    await t.connect();
    // A client that was away since before the events that are gone.
    for (const [name, tag, payload] of [
      ["shell", "orchestration.subscribeShell", { ...SHELL, afterSequence: 5 }],
      ["thread", "orchestration.subscribeThread", { ...threadPayload(t.id("long")), afterSequence: 5 }],
    ]) {
      const back = await t.subscribe(`back in the ${name}`, tag, payload);
      await back.waitFor(synchronized, "synchronized");
      seen[`back in the ${name}`] = back.items[0].kind;
      await back.close();
    }
    for (const [name, password] of [["long", "heron"], ["fork", "heron"], ["rewound", "plum"], ["open", "fig"]]) {
      const watched = await watchThread(t, t.id(name), name);
      const { status, answer } = await say(t, watched, t.id(name), `after-${name}`, "PARITY RECALL");
      seen[`recall in ${name}`] = status === "completed" && answer.includes(password) ? "ok" : `${status}: ${answer}`;
      await watched.close();
    }
    const long = t.id("long");
    const { runs } = await projection(t, long);
    await fork(t, "fork-after", long, runs.find((entry) => entry.ordinal === 3).id);
    const forked = await watchThread(t, t.id("fork-after"), "fork after");
    const { status, answer } = await say(t, forked, t.id("fork-after"), "in-fork-after", "PARITY RECALL");
    seen["recall in a new fork of an old turn"] = status === "completed" && answer.includes("heron") ? "ok" : `${status}: ${answer}`;
    await forked.close();
    const watched = await watchThread(t, long, "long");
    await undo(t, watched, long, 2);
    const undone = await projection(t, long);
    seen["undo to an old turn"] = undone.runs.filter((entry) => entry.status !== "rolled_back").length === 2 ? "ok" : JSON.stringify(undone.runs.map((entry) => entry.status));
    seen["and on from there"] = (await say(t, watched, long, "after-undo", "PARITY RECALL")).status === "completed" ? "ok" : "not completed";
    await watched.close();
    const once = await projection(t, long);
    await t.dispatch("send again", {
      type: "message.dispatch",
      commandId: t.id("send-long-1"),
      createdBy: "user",
      creationSource: "web",
      threadId: long,
      messageId: t.id("message-long-1"),
      text: "The password is heron",
      attachments: [],
      dispatchMode: { type: "queue_after_active" },
    });
    await t.settle(1000);
    const twice = await projection(t, long);
    seen["a command that comes twice"] = JSON.stringify(once) === JSON.stringify(twice) ? "ok" : `${once.runs.length} runs, then ${twice.runs.length}`;
  },
};

try {
  const origin = createSandbox(root, "origin");
  await play(home, origin, UPSTREAM_SERVER);
  open(origin, addOldRows);
  const [theirs, ours, untouched, wired] = ["theirs", "ours", "untouched", "wired"].map((name) => copy(origin, name));

  const now = Date.now();
  const total = open(origin, (db) => count(db, "SELECT COUNT(*) FROM orchestration_events"));
  console.log(`${total} events before`);
  let gone = 0;
  for (const later of [0, DAY - 1, DAY, 8 * DAY]) {
    const at = new Date(now + later).toISOString();
    const script = readFileSync(join(import.meta.dirname, "prune-file.mjs"));
    const node = (file) =>
      execFileSync("node", ["--no-warnings", "--input-type=module", "-", file, at], { cwd: join(UPSTREAM, "apps/server"), input: script, encoding: "utf8", env: origin.env });
    const upstream = JSON.parse(node(databaseOf(theirs)));
    const mine = JSON.parse(execFileSync(prune, [join(ours.base, "userdata"), at], { encoding: "utf8", env: ours.env }));
    console.log(`      after ${later / DAY} days: ${JSON.stringify(mine)}`);
    const { counted, ...answer } = mine;
    check("the same numbers as upstream's", JSON.stringify(answer) === JSON.stringify(upstream), JSON.stringify(upstream));
    check("as many as were counted", JSON.stringify(counted) === JSON.stringify(mine.deleted));
    const [a, b] = [theirs, ours].map((sandbox) => open(sandbox, rowsOf));
    const different = [...new Set([...Object.keys(a), ...Object.keys(b)])].filter((table) => JSON.stringify(a[table]) !== JSON.stringify(b[table]));
    check(
      `the same rows in ${Object.keys(a).length} tables`,
      different.length === 0,
      different.map((table) => {
        const [left, right] = [new Set(a[table]), new Set(b[table])];
        return `${table}: only upstream ${[...left].filter((row) => !right.has(row)).slice(0, 3)}; only talia ${[...right].filter((row) => !left.has(row)).slice(0, 3)}`;
      }).join("\n"),
    );
    gone += mine.deleted.events;
  }
  check("most of the events are gone", gone > total / 2, `${gone} of ${total}`);

  const [before, after] = [{}, {}];
  await play(reading(before), untouched, TALIA_SERVER);
  await play(reading(after), copy(ours, "ours-read"), TALIA_SERVER);
  for (const [what, shown] of Object.entries(before)) {
    const [a, b] = [shown, after[what]].map((value) => JSON.stringify(value));
    let at = 0;
    while (at < a.length && a[at] === b?.[at]) at += 1;
    check(`${what}: as before (${a.length} characters)`, a === b && a.length > 100, `${a.slice(Math.max(0, at - 80), at + 120)}\n      now ${b?.slice(Math.max(0, at - 80), at + 120)}`);
  }

  await play(goOn, ours, TALIA_SERVER);
  for (const [what, found] of Object.entries(seen)) check(what, found === (what.startsWith("back in") ? "snapshot" : "ok"), found);

  // The server does it by itself, a minute after its start.
  open(wired, (db) =>
    db
      .prepare("INSERT INTO orchestration_v2_projection_metadata VALUES ('event-log-prune-mark', 2, ?, ?)")
      .run(count(db, "SELECT MAX(sequence) FROM orchestration_events"), new Date(now - DAY - 60_000).toISOString()),
  );
  await play({
    title: "a server that runs",
    async run(t) {
      await t.connect();
      await t.settle(75_000);
      await projection(t, t.id("long"));
    },
  }, wired, TALIA_SERVER);
  const left = open(wired, (db) => count(db, "SELECT COUNT(*) FROM orchestration_events"));
  check("a running server deletes them by itself", left < total / 2, `${left} of ${total}`);
  const said = readFileSync(wired.serverLog, "utf8").split("\n").filter((line) => /no longer needs/.test(line));
  check("and says how many it counted and deleted", said.length >= 2, said.join("\n"));
  console.log(said.map((line) => `      ${line}`).join("\n"));
} catch (error) {
  console.error(error);
  failed += 1;
}
console.log(failed === 0 ? "\nall as it should be" : `\n${failed} failed`);
process.exit(failed === 0 ? 0 : 1);

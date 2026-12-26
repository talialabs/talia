// Makes a small home with a released T3 Code, for tests/it/versions.rs: that release's own
// server, downloaded from its page, writes the database. Nothing in it is anybody's: the agent is the
// scripted `claude` of parity/, and every word is made up.
//
//   scripts/heavy crates/talia-import/tests/versions/make 0.1.17 [more versions]
//   scripts/heavy crates/talia-import/tests/versions/make --recent [how many]
//
// It leaves `homes/<version>.tar.zst` (the home as that server had it while it worked) and
// `homes/<version>.json`: what the server itself said of its projects and threads, to be found again after an
// import. `--recent` makes those of the newest stable releases (8) and of the newest nightly that are not there yet.
//
// A step that an older release refuses is noted under `refused`, and the home goes without it.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { hostname, userInfo } from "node:os";
import { join } from "node:path";
import { backup, DatabaseSync } from "node:sqlite";
import { constants, zstdCompressSync } from "node:zlib";

import { UPSTREAM } from "../../../../parity/lib/upstream.mjs";
import { connect } from "./wire.mjs";

const { createSandbox } = await import("../../../../parity/lib/run/sandbox.mjs");
const { freePort, killEverything, startServer } = await import("../../../../parity/lib/run/server.mjs");

const RELEASES = "https://github.com/pingdotgg/t3code/releases/download";
const LIST = "https://api.github.com/repos/pingdotgg/t3code/releases?per_page=100";
const HOMES = join(import.meta.dirname, "homes");
// The paths are in the rows, so they are the same wherever this runs.
const WORK = "/tmp/t3-code-home";
const MODEL = { instanceId: "claudeAgent", model: "claude-sonnet-4-6" };
const KEY = "made-up-key";
/** A red dot. */
const PICTURE =
  "iVBORw0KGgoAAAANSUhEUgAAAAUAAAAFCAYAAACNbyblAAAAHElEQVQI12P4//8/w38GIAXDIBKE0DHxgljNBAAO9TXL0Y4OHwAAAABJRU5ErkJggg==";

async function recent(count) {
  const answer = await fetch(LIST);
  if (!answer.ok) throw new Error(`the list of releases answered ${answer.status}`);
  const names = (await answer.json()).map((release) => release.tag_name);
  const stable = names.filter((name) => /^v\d+\.\d+\.\d+$/.test(name)).slice(0, count);
  const nightly = names.find((name) => /-nightly\./.test(name));
  return [...stable, nightly].filter(Boolean).map((name) => name.slice(1));
}

/** The unpacked server of a release, its checksum compared with the release's own list. */
async function download(version, folder) {
  const name = `t3-${version}-linux-x64`;
  const get = async (file) => {
    const answer = await fetch(`${RELEASES}/v${version}/${file}`);
    if (!answer.ok) throw new Error(`${file} of ${version} answered ${answer.status}`);
    return Buffer.from(await answer.arrayBuffer());
  };
  const archive = await get(`${name}.tar.gz`);
  const sums = (await get("SHA256SUMS")).toString();
  const sum = createHash("sha256").update(archive).digest("hex");
  if (!sums.split("\n").includes(`${sum}  ${name}.tar.gz`)) throw new Error(`${name} is not what the release says`);
  mkdirSync(folder, { recursive: true });
  execFileSync("tar", ["xzf", "-", "-C", folder], { input: archive });
  // `t3-<version>-linux-x64`, and without the version since 0.1.18.
  const [unpacked] = readdirSync(folder);
  return join(folder, unpacked, "t3");
}

/** What a person does in a few weeks, as far as this release can. */
async function live(client, sandbox, made) {
  const refused = [];
  const step = async (what, tag, payload) => {
    const answer = await client.call(tag, payload);
    if (!answer.ok) {
      refused.push(what);
      console.log(`  no ${what}: ${answer.why.slice(0, 160)}`);
    }
    return answer;
  };
  const now = () => new Date().toISOString();
  const command = (body) => ({ commandId: `made-${body.type}-${body.threadId ?? body.projectId}-${Math.random()}`, ...body });
  const dispatch = (what, body) => step(what, "orchestration.dispatchCommand", command(body));

  // Which generation: the first one keeps projects among the threads' commands.
  const older = join(sandbox.base, "notes");
  const project = async (id, title, workspaceRoot) => {
    const body = command({ type: "project.create", projectId: id, title, workspaceRoot });
    const answer = await client.call("projects.mutate", body);
    if (answer.ok) return "projects.mutate";
    const first = await client.call("orchestration.dispatchCommand", { ...body, createdAt: now() });
    if (!first.ok) throw new Error(`no project: ${answer.why} / ${first.why}`);
    return "orchestration.dispatchCommand";
  };
  mkdirSync(older, { recursive: true });
  const mutate = await project("made-shop", "Shop", sandbox.project);
  await project("made-notes", "Notes", older);
  const first = mutate !== "projects.mutate";

  const patch = {
    defaultModelSelection: MODEL,
    sidebarAutoSettleAfterDays: 3,
    storageCleanup: { worktreeOnMerge: true },
    threadGroupsEnabled: true,
    providerInstances: {
      claude_work: {
        driver: "claudeAgent",
        displayName: "Work",
        enabled: true,
        environment: [
          { name: "WORK_KEY", value: KEY, sensitive: true },
          { name: "WORK_NAME", value: "shown", sensitive: false },
        ],
        config: { enabled: true },
      },
    },
    mcpServers: {
      tracker: {
        enabled: false,
        transport: {
          type: "http",
          url: "https://mcp.invalid/mcp",
          headers: [{ name: "Authorization", value: KEY, sensitive: true }],
        },
      },
    },
  };
  for (const [name, value] of Object.entries(patch)) {
    await step(`setting ${name}`, "server.updateSettings", { patch: { [name]: value } });
  }
  await step("keybinding", "server.upsertKeybinding", { key: "mod+alt+9", command: "sidebar.toggle" });

  const thread = async (id, title, more = {}) => {
    const answer = await dispatch(`thread ${id}`, {
      type: "thread.create",
      threadId: id,
      projectId: "made-shop",
      title,
      modelSelection: MODEL,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      ...(first ? { createdAt: now() } : { createdBy: "user", creationSource: "web" }),
      ...more,
    });
    if (!answer.ok) throw new Error(`no thread ${id}: ${answer.why}`);
  };
  const count = (sql, ...values) => {
    const file = join(sandbox.base, "userdata", first ? "state.sqlite" : "statev2.sqlite");
    const db = new DatabaseSync(file, { readOnly: true, timeout: 5000 });
    try {
      return db.prepare(sql).get(...values).found;
    } finally {
      db.close();
    }
  };
  const ended = (id) =>
    first
      ? count(
          "SELECT COUNT(*) AS found FROM projection_thread_messages WHERE thread_id = ? AND role = 'assistant' AND is_streaming = 0",
          id,
        )
      : count(
          "SELECT COUNT(*) AS found FROM orchestration_v2_projection_runs WHERE thread_id = ? AND status = 'completed'",
          id,
        );
  let messages = 0;
  const say = async (id, text, { attachments = [], waits = true, queue = false } = {}) => {
    messages += 1;
    const messageId = `made-message-${messages}`;
    const before = ended(id);
    const answer = first
      ? await dispatch(`message ${text}`, {
          type: "thread.turn.start",
          threadId: id,
          message: { messageId, role: "user", text, attachments },
          runtimeMode: "full-access",
          interactionMode: "default",
          createdAt: now(),
        })
      : await dispatch(`message ${text}`, {
          type: "message.dispatch",
          createdBy: "user",
          creationSource: "web",
          threadId: id,
          messageId,
          text,
          attachments,
          dispatchMode: { type: queue ? "queue_after_active" : "start_immediately" },
        });
    if (!answer.ok) throw new Error(`no message: ${answer.why}`);
    if (waits) await client.until(() => ended(id) > before, `the end of "${text}"`);
  };

  await thread("made-long", "Prices with tax");
  await say("made-long", "PARITY WRITE a file for the prices");
  await say("made-long", "PARITY SAY The tax is 21 percent");
  const picture = {
    type: "image",
    name: "dot.png",
    mimeType: "image/png",
    sizeBytes: Buffer.from(PICTURE, "base64").length,
    dataUrl: `data:image/png;base64,${PICTURE}`,
  };
  // The first generation takes it with the message.
  let attachments = [picture];
  if (!first) {
    const messageId = `made-message-${messages + 1}`;
    const kept = await step("picture", "assets.persistChatAttachments", {
      threadId: "made-long",
      messageId,
      attachments,
    });
    attachments = kept.ok ? kept.value.attachments : [];
  }
  await say("made-long", "PARITY SAY A red dot", { attachments });

  await thread("made-pinned", "Pinned");
  await say("made-pinned", "PARITY PLAN the week");
  await dispatch("pin", { type: "thread.pin", threadId: "made-pinned" });

  await thread("made-archived", "Put away", { projectId: "made-notes" });
  await say("made-archived", "PARITY SAY Goodbye");
  await client.delay(1000);
  await dispatch("archive", { type: "thread.archive", threadId: "made-archived" });

  await thread("made-settled", "Done with");
  await say("made-settled", "PARITY SAY Done");
  await client.delay(1000);
  await dispatch("settled thread", { type: "thread.settle", threadId: "made-settled" });

  await thread("made-snoozed", "Until spring");
  await say("made-snoozed", "PARITY SAY Later");
  await client.delay(1000);
  await dispatch("snooze", { type: "thread.snooze", threadId: "made-snoozed", snoozedUntil: "2027-04-01T08:00:00.000Z" });

  const tree = join(sandbox.base, "worktrees", "shop", "stock");
  execFileSync("git", ["worktree", "add", "-q", "-b", "t3/stock", tree], { cwd: sandbox.project, env: sandbox.env });
  await thread("made-tree", "Stock in a worktree", { branch: "t3/stock", worktreePath: tree });
  await say("made-tree", "PARITY WRITE a file of the stock");
  // A pinned thread cannot be in one.
  await dispatch("group", { type: "thread.group.set", threadId: "made-tree", group: { id: "launch", name: "Launch" } });

  await step("schedule", "scheduledTasks.upsert", {
    commandId: "made-schedule",
    title: "Every morning",
    prompt: "PARITY SAY Good morning",
    enabled: true,
    schedule: { type: "interval", everyMs: 86_400_000 },
    projectId: "made-shop",
    workspaceStrategy: { type: "root" },
    modelSelection: MODEL,
    runtimeMode: "full-access",
    interactionMode: "default",
  });

  // At work, and with a message that waits, when the copy is made.
  await thread("made-busy", "Still at work");
  await say("made-busy", "PARITY SAY Ready");
  await say("made-busy", "PARITY HOLD the turn", { waits: false });
  await client.delay(1500);
  if (!first) {
    await say("made-busy", "PARITY SAY From the queue", { waits: false, queue: true }).catch(() => refused.push("queue"));
  }
  await client.delay(1500);
  Object.assign(made, { refused, generation: first ? 1 : 2 });
}

/** What the server says of its threads, in words that a test finds again. */
async function told(client, made) {
  const archive = await client.call("orchestration.getArchivedShellSnapshot", {});
  const shell = await client.listen(
    "orchestration.subscribeShell",
    {},
    (items) => items.some((item) => item.kind === "snapshot"),
    "the list of threads",
  );
  const { snapshot } = shell.find((item) => item.kind === "snapshot");
  const threads = [...snapshot.threads, ...(archive.ok ? archive.value.threads : [])];
  const byId = (a, b) => (a.id < b.id ? -1 : 1);
  const projects = { list: snapshot.projects };
  made.projects = projects.list.map(({ id, title, workspaceRoot }) => ({ id, title, workspaceRoot })).sort(byId);
  made.threads = [...new Map(threads.map((thread) => [thread.id, thread])).values()].sort(byId).map((thread) => ({
    id: thread.id,
    title: thread.title,
    projectId: thread.projectId,
    branch: thread.branch ?? null,
    pinned: Boolean(thread.pinnedAt),
    archived: Boolean(thread.archivedAt),
    settled: thread.settledOverride === "settled",
    snoozedUntil: thread.snoozedUntil ?? null,
    group: thread.group?.name ?? null,
  }));
}

/** The messages as the database has them, which is what every release shows. */
function messagesOf(file, generation) {
  const db = new DatabaseSync(file, { readOnly: true });
  const rows =
    generation === 1
      ? db.prepare("SELECT thread_id, role, text, attachments_json AS attachments FROM projection_thread_messages ORDER BY thread_id, created_at, message_id")
      : db.prepare(`SELECT thread_id, role, json_extract(payload_json, '$.text') AS text, json_extract(payload_json, '$.attachments') AS attachments
          FROM orchestration_v2_projection_messages ORDER BY thread_id, created_at, message_id`);
  const threads = {};
  for (const { thread_id: id, role, text, attachments } of rows.all()) {
    (threads[id] ??= []).push({ role, text, attachments: JSON.parse(attachments ?? "[]").length });
  }
  const { migration } = db.prepare("SELECT MAX(migration_id) AS migration FROM effect_sql_migrations").get();
  db.close();
  return { threads, migration };
}

/** Nothing of the person who runs this goes into the repository. */
function refuseWhatIsPrivate(bytes, what) {
  const text = bytes.toString("latin1");
  for (const word of [userInfo().username, hostname(), userInfo().homedir]) {
    if (word.length > 3 && word !== "root" && word !== "runner" && text.includes(word)) {
      throw new Error(`${what} has "${word}" in it`);
    }
  }
}

async function make(version) {
  rmSync(WORK, { recursive: true, force: true });
  console.log(`${version}: downloading`);
  const program = await download(version, join(WORK, "program"));
  const sandbox = createSandbox(WORK, "home");
  const port = await freePort();
  const command = `${program} serve --port {port} --host 127.0.0.1 --base-dir {base_dir}`;
  console.log(`${version}: working`);
  const server = await startServer({ command, upstream: UPSTREAM, sandbox, port });
  const made = { version };
  const copy = join(WORK, "copy");
  const state = join(sandbox.base, "userdata");
  const into = join(copy, "userdata");
  try {
    const client = await connect(server);
    await live(client, sandbox, made);
    await told(client, made);
    // As an import finds it: the server is at work.
    mkdirSync(into, { recursive: true });
    const name = made.generation === 1 ? "state.sqlite" : "statev2.sqlite";
    const db = new DatabaseSync(join(state, name), { readOnly: true, timeout: 5000 });
    await backup(db, join(into, name));
    db.close();
    client.close();
    const { threads, migration } = messagesOf(join(into, name), made.generation);
    made.migration = migration;
    for (const thread of made.threads) thread.messages = threads[thread.id] ?? [];
  } catch (error) {
    console.error(server.output().split("\n").slice(-20).join("\n"));
    throw error;
  } finally {
    await server.stop();
  }
  for (const name of ["settings.json", "keybindings.json", "attachments", "themes"]) {
    if (existsSync(join(state, name))) cpSync(join(state, name), join(into, name), { recursive: true });
  }
  // An import looks at the names of these files and never into them.
  mkdirSync(join(into, "secrets"), { recursive: true });
  for (const name of readdirSync(join(state, "secrets"))) writeFileSync(join(into, "secrets", name), "made up");

  const order = ["--sort=name", "--owner=0", "--group=0", "--numeric-owner", "--mtime=2026-01-01"];
  const tar = execFileSync("tar", [...order, "-cf", "-", "-C", copy, "userdata"], { maxBuffer: 1 << 30 });
  refuseWhatIsPrivate(tar, `the home of ${version}`);
  const text = `${JSON.stringify(made, null, 2)}\n`;
  refuseWhatIsPrivate(Buffer.from(text), `what ${version} says`);
  mkdirSync(HOMES, { recursive: true });
  const packed = zstdCompressSync(tar, { params: { [constants.ZSTD_c_compressionLevel]: 19 } });
  writeFileSync(join(HOMES, `${version}.tar.zst`), packed);
  writeFileSync(join(HOMES, `${version}.json`), text);
  rmSync(WORK, { recursive: true, force: true });
  const { refused, migration, threads } = made;
  console.log(
    `${version}: database ${migration}, ${threads.length} threads, ${Math.ceil(packed.length / 1024)} KB` +
      (refused.length ? `; it refused ${refused.join(", ")}` : ""),
  );
}

process.on("exit", killEverything);
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));
const asked = process.argv.slice(2);
let versions = asked;
if (asked[0] === "--recent") {
  const all = await recent(Number(asked[1] ?? 8));
  versions = all.filter((version) => !existsSync(join(HOMES, `${version}.json`)));
  console.log(versions.length ? `To make: ${versions.join(", ")}` : "Every recent release has its home.");
} else if (asked.length === 0) {
  console.error("usage: make <version>... | --recent [how many]");
  process.exit(2);
}
for (const version of versions) await make(version);
process.exit(0);

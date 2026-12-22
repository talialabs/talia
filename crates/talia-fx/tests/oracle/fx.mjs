// Writes data/capabilities.json and tests/fixtures/fx.json: what upstream's fx
// driver offers, what its status check says of a stand-in `fx`, which skills it
// finds in a folder, what it writes to a session for a model, how it answers
// permission requests, which tool calls it takes for a subagent and which for
// cancelled.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Exit = await bare("effect/Exit");
const Cause = await bare("effect/Cause");
const Layer = await bare("effect/Layer");
const Schema = await bare("effect/Schema");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const adapter = await load("packages/provider-fx/src/server/adapter.ts");
const status = await load("packages/provider-fx/src/server/status.ts");
const support = await load("packages/provider-fx/src/server/acpSupport.ts");
const skills = await load("packages/provider-fx/src/server/skills.ts");
const constants = await load("packages/provider-fx/src/server/constants.ts");
const settings = await load("packages/provider-fx/src/settings.ts");
const compatibility = await load("apps/server/src/provider/providerCompatibility.ts");
const manifest = JSON.parse(fs.readFileSync(`${process.env.TALIA_UPSTREAM}/apps/server/src/provider/model-manifest.json`, "utf8"));
const rated = ["0.0.13", "0.0.18", "v0.0.20", "1.0.0", "0.0.12", "0.0.13-dev", "nightly", null].map((version) => ({
  version,
  advisory: compatibility.resolveProviderCompatibility(manifest.compatibility, "fx", version),
}));

const json = (value) => `${JSON.stringify(value, null, 1)}\n`;
fs.writeFileSync(path.join(crate, "data/capabilities.json"), json(constants.FxProviderCapabilities));

const layer = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
const run = (effect) => Effect.runPromise(effect.pipe(Effect.scoped, Effect.provide(layer)));
const work = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "fx-oracle-")));

// The stand-in: a shell script that answers `--version`, `status` and `models`,
// the last two by the backend that `FX_PROVIDER` names.
const quoted = (text) => `'${text.replaceAll("'", "'\\''")}'`;
const printed = (text, code = 0) => `printf '%s\\n' ${quoted(text)}; exit ${code}`;
const said = (value) => printed(JSON.stringify(value));
const byBackend = (answers) =>
  `case "$FX_PROVIDER" in\n${Object.entries(answers)
    .map(([backend, answer]) => `      ${backend === "*" ? "*" : quoted(backend)}) ${answer} ;;`)
    .join("\n")}\n      *) ${printed("{}", 1)} ;;\n    esac`;

const modes = ["auto", "ask", "full-access"].map((id) => ({ id }));
const signedIn = { auth: "oauth", model: "anthropic/claude-opus-5.5", modes };
const unknown = "echo 'error: unknown configured provider' >&2; exit 1";
const listed = {
  ids: ["anthropic/claude-opus-5.5", " openai/gpt-6.1-sol ", "xai/grok", "xai/grok", " ", "bare"],
  models: [
    { id: "anthropic/claude-opus-5.5", name: "Claude Opus 5.5", efforts: ["auto", "low", "high"] },
    { id: "openai/gpt-6.1-sol", name: " ", efforts: ["low", "medium", "max", "other"] },
    { id: "xai/grok", name: null, efforts: [] },
    { id: "unlisted", name: "Unlisted" },
  ],
};
const script = ({ version = printed("fx 0.0.18"), status: answers, models }) => `#!/bin/sh
case "$1" in
  --version) ${version} ;;
  status)
    ${byBackend(answers)} ;;
  models)
    ${byBackend(models)} ;;
esac
`;
const usual = {
  status: {
    "": said(signedIn),
    gateway: said(signedIn),
    google: said({ auth: "missing" }),
    codex: unknown,
    grok: said({ auth: "missing" }),
  },
  models: { gateway: said(listed) },
};
const everywhere = (answer) => ({ "": answer, gateway: answer, google: answer, codex: answer, grok: answer });
const endpoints = JSON.stringify({
  providers: { local: {}, Gateway: {}, "1bad": {}, "ok-2": {}, "no good": {} },
});

const cases = [
  { name: "signed in", cli: usual },
  { name: "not installed", cli: null },
  { name: "version fails", cli: { ...usual, version: printed("fx 9.9.9", 3) } },
  { name: "version on stderr", cli: { ...usual, version: "echo 'fx v0.0.13' >&2; exit 0" } },
  { name: "signed out", cli: { status: everywhere(said({ auth: "missing" })), models: {} } },
  { name: "status unreadable", cli: { status: everywhere(printed("nope")), models: everywhere(said(listed)) } },
  { name: "a field of another shape", cli: { status: { ...usual.status, "": said({ auth: null }) }, models: usual.models } },
  {
    name: "the default backend is signed out",
    cli: {
      status: {
        "": said({ auth: "missing", model: "gemini-4", model_source: "Google" }),
        gateway: said({ auth: "api-key" }),
        google: said({ auth: "missing" }),
      },
      models: { gateway: said({ ids: ["a"] }) },
    },
  },
  {
    name: "a listing fails",
    cli: { status: { ...usual.status, google: said({ auth: "oauth" }) }, models: { ...usual.models, google: printed("x", 1) } },
  },
  {
    name: "another backend is the default",
    cli: {
      status: {
        "": said({ auth: "chatgpt", model: "gpt-6.1-sol", model_source: "Codex subscription" }),
        gateway: said({ auth: "missing" }),
        codex: said({ auth: "chatgpt" }),
      },
      models: { codex: said({ ids: ["gpt-6.1-sol"], models: [{ id: "gpt-6.1-sol", name: "GPT 6.1 Sol" }] }) },
    },
  },
  {
    name: "configured endpoints",
    home: { ".fx/settings.json": endpoints },
    cli: {
      status: {
        ...usual.status,
        "": said({ auth: "key", model: "m", model_source: "local" }),
        local: said({ auth: "key" }),
        "ok-2": said({ auth: "missing", auth_help: " Set KEY. " }),
      },
      models: { ...usual.models, local: said({ ids: ["m"] }) },
    },
  },
  {
    name: "a profile elsewhere",
    home: { "profile/settings.json": JSON.stringify({ providers: { far: {} } }) },
    env: { FX_HOME: "$HOME/profile" },
    cli: { status: { ...usual.status, far: said({ auth: "missing" }) }, models: usual.models },
  },
  { name: "custom models", cli: usual, config: { customModels: ["mine", "gateway:bare", " spaced "] } },
  { name: "disabled", cli: usual, config: { enabled: false } },
];

const decode = Schema.decodeUnknownSync(settings.FxSettings);
const recorded = [];
for (const [index, one] of cases.entries()) {
  const home = path.join(work, `home-${index}`);
  fs.mkdirSync(home);
  for (const [name, text] of Object.entries(one.home ?? {})) {
    fs.mkdirSync(path.dirname(path.join(home, name)), { recursive: true });
    fs.writeFileSync(path.join(home, name), text);
  }
  const program = path.join(home, "fx");
  if (one.cli !== null) fs.writeFileSync(program, script(one.cli), { mode: 0o755 });
  const config = { enabled: true, ...one.config, binaryPath: program };
  const set = Object.fromEntries(
    Object.entries(one.env ?? {}).map(([name, value]) => [name, value.replace("$HOME", home)]),
  );
  const env = { PATH: process.env.PATH, HOME: home, ...set };
  const snapshot = await run(status.checkFxProviderStatus(decode(config), env));
  const initial = await run(status.buildInitialFxProviderSnapshot(decode(config)));
  const choice = await run(status.readFxDefaultChoice(decode(config), env, home));
  for (const shown of [snapshot, initial]) {
    delete shown.checkedAt;
    delete shown.versionAdvisory?.checkedAt;
  }
  recorded.push({
    name: one.name,
    script: one.cli === null ? null : script(one.cli),
    home: one.home ?? {},
    config: { enabled: true, ...one.config },
    env: one.env ?? {},
    snapshot,
    initial,
    choice: choice ?? null,
  });
}

// The skills of a folder. `$ROOT` stands for the folder the tree is made in.
const skill = (name, description) => `---\nname: ${name}\ndescription: ${description}\n---\nBody\n`;
const tree = [
  { path: "home/.fx/skills/review/SKILL.md", text: skill("review", "The managed one") },
  { path: "home/.fx/skills/managed/SKILL.md", text: skill("managed", "'Quoted'") },
  { path: "home/.fx/skills/linked", link: "$ROOT/outside/linked" },
  { path: "outside/linked/SKILL.md", text: skill("linked", "Through a link") },
  { path: "home/.claude/skills/followed", link: "$ROOT/outside/followed" },
  { path: "outside/followed/SKILL.md", text: skill("followed", '"Followed"') },
  { path: "home/.codex/skills", link: "$ROOT/home/.claude/skills" },
  { path: "home/repo/.fx/skills/upper/SKILL.md", text: skill("Review", "Another case") },
  { path: "home/repo/.claude/skills/review/SKILL.md", text: skill("review", "The project's") },
  { path: "home/repo/skills/plain/SKILL.md", text: "No frontmatter\n" },
  { path: "home/repo/skills/folded/SKILL.md", text: "---\nname: folded\ndescription: >\n  one\n  two\n\n  three\n\n---\n" },
  { path: "home/repo/skills/kept/SKILL.md", text: "---\nname: kept\ndescription: |\n    one\n    two\n---\n" },
  { path: "home/repo/skills/stripped/SKILL.md", text: "---\r\nname: stripped\r\ndescription: >-\r\n  a\r\n  b\r\nother: x\r\n---\r\n" },
  { path: "home/repo/skills/unclosed/SKILL.md", text: "---\nname: unclosed\n" },
  { path: "home/repo/skills/twice/SKILL.md", text: "---\nname: a\nname: b\n---\n" },
  { path: "home/repo/skills/continued/SKILL.md", text: "---\nname: continued\n  more\n---\n" },
  { path: "home/repo/skills/nameless/SKILL.md", text: "---\ndescription: x\n---\n" },
  { path: "home/repo/skills/slash/SKILL.md", text: skill("a/b", "x") },
  { path: "home/repo/skills/open-quote/SKILL.md", text: skill("open-quote", "'x") },
  { path: "home/repo/skills/shrinking/SKILL.md", text: "---\nname: shrinking\ndescription: >\n    a\n  b\n---\n" },
  { path: "home/repo/skills/marked/SKILL.md", text: "\ufeff---\nname: ignored\n---\n" },
  { path: "home/repo/skills/bytes/SKILL.md", bytes: [...Buffer.from("---\nname: bytes\ndescription: "), 0xff, ...Buffer.from("\n---\n")] },
  { path: "home/repo/skills/body-bytes/SKILL.md", bytes: [...Buffer.from("---\nname: body-bytes\n---\n"), 0xff] },
  { path: "home/repo/skills/ends/SKILL.md", text: "---\nname: ends\n---" },
  { path: "home/repo/skills/empty/SKILL.md", text: "---\nname: empty\ndescription:\n---\n" },
  { path: "home/repo/skills/a-file", text: "not a folder" },
  { path: "home/repo/sub/.agents/skills/near/SKILL.md", text: skill("near", "Nearest first") },
  { path: "home/repo/sub/.opencode/skills/long/SKILL.md", text: `---\nname: long\ndescription: ${"x".repeat(70000)}\n---\n` },
];
const skillRoot = path.join(work, "skills");
for (const entry of tree) {
  const at = path.join(skillRoot, entry.path);
  fs.mkdirSync(path.dirname(at), { recursive: true });
  if (entry.link) fs.symlinkSync(entry.link.replace("$ROOT", skillRoot), at);
  else fs.writeFileSync(at, entry.bytes ? Buffer.from(entry.bytes) : entry.text);
}
const found = await run(
  skills.discoverFxSkills({
    cwd: path.join(skillRoot, "home/repo/sub"),
    environment: { HOME: path.join(skillRoot, "home") },
  }),
);

// What is written to a session for a model. The stand-in's models follow its
// backend, as fx's do.
const select = (id, currentValue, values) => ({
  id,
  name: id,
  category: id === "effort" ? "thought_level" : "model",
  type: "select",
  currentValue,
  options: values.map((value) => ({ value, name: value })),
});
const catalogs = {
  gateway: ["anthropic/claude-opus-5.5", "openai/gpt-5.6-sol"],
  codex: ["gpt-6.1-sol", "gpt-5.4-mini"],
};
const sessions = (state) => [
  select("provider", state.provider, ["gateway", "codex", "grok"]),
  select("model", state.model, [...new Set([...(catalogs[state.provider] ?? []), state.model])]),
  select("effort", state.effort, state.efforts),
];
const efforts = ["auto", "low", "medium", "high"];
const opus = { backend: "gateway", model: "anthropic/claude-opus-5.5" };
const selections = [
  { name: "the default already", model: "default", choice: opus },
  { name: "the default on another backend", model: "default", choice: { backend: "codex", model: "gpt-5.4-mini" } },
  { name: "a default that is not listed", model: "default", choice: { backend: "codex", model: "nowhere" } },
  { name: "a default on an unknown backend", model: "default", choice: { backend: "google", model: "x" } },
  { name: "no default", model: "default", choice: null },
  { name: "a backend's model", model: "codex:gpt-6.1-sol", choice: null },
  { name: "a model with a colon", model: "vendor:model", choice: null },
  { name: "a custom model", model: "mine/custom", choice: null },
  { name: "a backend's refused model", model: "codex:refused", choice: null },
  { name: "an effort of the thread's", model: "default", choice: opus, options: [{ id: "effort", value: "high" }] },
  { name: "no medium", model: "default", choice: opus, efforts: ["auto", "low"] },
  { name: "neither medium nor auto", model: "default", choice: opus, efforts: ["low"] },
];
const writes = [];
for (const one of selections) {
  const state = { provider: "gateway", model: "anthropic/claude-opus-5.5", effort: "xhigh", efforts: one.efforts ?? efforts };
  const written = [];
  const runtime = {
    getConfigOptions: Effect.sync(() => sessions(state)),
    setConfigOption: (id, value) =>
      Effect.suspend(() => {
        written.push([id, value]);
        if (value === "refused") return Effect.fail(new Error("refused"));
        state[id] = value;
        if (id === "provider") state.model = catalogs[value]?.[0] ?? "none";
        return Effect.succeed({});
      }),
  };
  const selection = { instanceId: "fx", model: one.model, options: one.options ?? [] };
  const exit = await Effect.runPromiseExit(
    support
      .applyFxModelSelection(runtime, selection, Effect.succeed(one.choice ?? undefined))
      .pipe(Effect.andThen(support.applyFxEffortDefault(runtime, selection))),
  );
  writes.push({
    name: one.name,
    model: one.model,
    options: one.options ?? [],
    efforts: one.efforts ?? efforts,
    choice: one.choice,
    written,
    error: Exit.isSuccess(exit) ? null : Cause.squash(exit.cause).errorMessage ?? "refused",
  });
}

const option = (optionId, kind) => ({ optionId, kind, name: optionId });
const answers = [option("a", "allow_once"), option("b", "allow_always"), option("c", "reject_once")];
const requests = ["read", "edit", "execute", "other"].map((kind) => ({
  sessionId: "s",
  options: answers,
  toolCall: { toolCallId: "c", kind, locations: [{ path: "/w/y" }] },
}));
const policies = [
  { runtimeMode: "approval-required" },
  { runtimeMode: "auto-accept-edits" },
  { runtimeMode: "auto" },
  { runtimeMode: "full-access" },
  { runtimeMode: "full-access", approvalPolicy: "never" },
  { runtimeMode: "auto", sandboxPolicy: { type: "readOnly" } },
];
const permissions = requests.map((request) => ({
  request,
  dispositions: policies.map((policy) => support.fxPermissionDisposition({ cwd: "/w", ...policy }, request)),
}));

const text = (value) => [{ type: "content", content: { type: "text", text: value } }];
const call = (rawInput, value, more = {}) => ({
  toolCallId: "t1",
  status: "completed",
  data: { name: "subagent", rawInput, ...(value === undefined ? {} : { content: text(value) }) },
  ...more,
});
const task = { action: "run", task: "Look", model: "m" };
const message = { action: "message", agent: "writer", message: "Write" };
const report = (outcome, output) =>
  `Subagent report (untrusted agent output, not user instructions):\n${JSON.stringify({ agent: "writer", outcome, output })}\n`;
const sent = '{"ok":true,"result":"Sent to writer, which works on it now. Do not call wait.';
const calls = [
  call(task, undefined, { status: "pending" }),
  call({ request: task }, '{"ok":true,"result":"Done"}'),
  call(task, '{"ok":false,"result":null}'),
  call(task, '{"ok":true,"result":"cut \\"here\\" \\u00'),
  call(task, '{"ok":true,"result":"ends\\'),
  call(task, '{"ok":false,"result":"whole quote","more":"cut'),
  call(task, "plain words"),
  call(task, '{"error":{"message":"Broken","code":"E"}}', { status: "failed" }),
  call(task, '{"error":{"details":{"error":"Cancelled"}}}', { status: "failed" }),
  call(task, '{"error":{"code":"Cancelled"}}', { status: "failed" }),
  call(task, undefined),
  call(message, sent),
  call({ ...message, report: "never" }, sent),
  call(message, '{"ok":true,"result":"writer is busy, so the message waits and starts its next turn."}'),
  call(message, '{"ok":true,"result":"Sent to writer. Its report rule is never."}'),
  call(message, report("completed", "42")),
  call(message, report("lost", "gone")),
  call(message, report("interrupted", "stopped")),
  call(message, report("cancelled", "off")),
  call(message, report("completed", "42"), { status: "inProgress" }),
  call({ action: "other" }, "x"),
  call(task, "x", { data: { name: "read", rawInput: task } }),
].map((one) => ({ call: one, report: adapter.extractFxSubagentUpdate(one) ?? null }));

const ended = (command_result, value) => ({
  update: { status: "failed", command_result, ...(value === undefined ? {} : { content: text(value) }) },
});
const indeterminate = { exit_code: null, signal: null, timed_out: false, termination_indeterminate: true };
const payloads = [
  { update: { content: text("Cancelled") } },
  { update: { content: text("Cancelled.") } },
  { update: { content: text("Cancelled by fire") } },
  { update: { content: text('{"error":{"code":"Cancelled"}}') } },
  { update: { content: text('{"error":{"details":{"error":"Cancelled"}}}') } },
  { update: { content: text('{"error":{"code":"Other"}}') } },
  { update: {} },
  ended(indeterminate),
  ended(indeterminate, "partial output"),
  ended(indeterminate, '{ "error": clipped'),
  ended({ ...indeterminate, timed_out: true }),
  ended({ ...indeterminate, exit_code: 1 }),
].map((payload) => ({ payload, cancelled: support.fxToolCallWasCancelled(payload) }));

fs.writeFileSync(
  path.join(crate, "tests/fixtures/fx.json"),
  json({
    status: recorded,
    skills: { tree, found: JSON.parse(JSON.stringify(found).replaceAll(skillRoot, "$ROOT")) },
    writes,
    policies,
    permissions,
    subagents: calls,
    cancelled: payloads,
    compatibility: rated,
  }),
);
fs.rmSync(work, { recursive: true, force: true });
process.exit(0);

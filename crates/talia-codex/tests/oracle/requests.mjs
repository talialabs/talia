// Records into tests/fixtures/requests.json what upstream's own helpers say
// about approvals, answers and permissions; `src/oracle_tests.rs` compares.
import * as fs from "node:fs";
import { adapters, bare, crate, exposing, load } from "./upstream.mjs";

const names = [
  "codexCommandApprovalPrompt",
  "codexFileChangeApprovalPrompt",
  "codexPermissionsApprovalPrompt",
  "providerRequestKindFromPermissions",
  "permissionsResponseFromDecision",
  "toCodexUserInputAnswers",
  "codexTurnPermissions",
  "codexLoadPermissions",
  "codexReasoningEffort",
];
exposing(`${adapters}/CodexAdapter.ts`, names);
const Adapter = await load(`${adapters}/CodexAdapter.ts`);
const Effect = await bare("effect/Effect");
const Schema = await bare("effect/Schema");
const Codex = await load("packages/effect-codex-app-server/src/_generated/schema.gen.ts");

/** Each input with what `of` answers; `null` stands for nothing. */
const cases = (inputs, of) => inputs.map((input) => ({ input, output: of(input) ?? null }));

const commands = [
  {},
  { command: "ls -la" },
  { command: "  ", cwd: " " },
  { command: " npm test ", cwd: "/work" },
  { command: "curl x", networkApprovalContext: { protocol: "https", host: "example.org" } },
  { networkApprovalContext: { protocol: "socks5Tcp", host: "example.org" } },
];
const changes = [
  {},
  { fileChanges: { "b.txt": { type: "add" }, "a.txt": { type: "delete" }, "B.txt": { type: "add" } } },
  { fileChanges: { "a.txt": { type: "update", move_path: "c.txt" }, "ä.txt": { type: "update", move_path: null } } },
  { fileChanges: { "a_1": { type: "add" }, "a-1": { type: "add" }, "a10": { type: "add" }, "a2": { type: "add" } } },
  { grantRoot: " /work/out " },
  { grantRoot: "  ", fileChanges: { x: { type: "update" } } },
];
const special = (value) => ({ type: "special", value });
const permissions = [
  {},
  { network: { enabled: true } },
  { network: { enabled: false } },
  { fileSystem: { read: ["/a", "/b"], write: [] } },
  { fileSystem: { read: ["/a"], write: ["/b"] }, network: { enabled: true } },
  { fileSystem: { write: ["/a"], entries: [{ access: "write", path: { type: "path", path: "/a" } }] } },
  { fileSystem: { entries: [{ access: "read", path: { type: "glob_pattern", pattern: "**/*.env" } }] } },
  {
    fileSystem: {
      entries: [
        { kind: "root" },
        { kind: "slash_tmp" },
        { kind: "tmpdir" },
        { kind: "minimal" },
        { kind: "project_roots" },
        { kind: "project_roots", subpath: "docs" },
        { kind: "unknown", path: "somewhere", subpath: "x" },
        { kind: "unknown", path: "" },
      ].map((value) => ({ access: "read", path: special(value) })),
    },
  },
  { fileSystem: { entries: [{ access: "none", path: special({ kind: "root" }) }] } },
];
const entry = (path, access = "write") => ({ fileSystem: { entries: [{ access, path }] } });
// What the app-server may ask for, now or in a newer version. The adapter only
// sees what the client's schema makes of it; `null`: the request fails.
const asked = [
  ...permissions,
  null,
  [],
  "all",
  { screen: { enabled: true } },
  { network: { enabled: true, hosts: ["example.org"] }, camera: true },
  { network: { enabled: null }, fileSystem: null },
  { network: null },
  { network: { enabled: "yes" } },
  { network: true },
  { fileSystem: { read: ["/a"], execute: ["/b"], globScanMaxDepth: 3 } },
  { fileSystem: { read: null, write: null, entries: null, globScanMaxDepth: null } },
  { fileSystem: { read: ["/a", 7] } },
  { fileSystem: { globScanMaxDepth: 0 } },
  { fileSystem: { globScanMaxDepth: 1.5 } },
  { fileSystem: { globScanMaxDepth: "2" } },
  entry({ type: "path", path: "/a", follow: true }),
  { fileSystem: { entries: [{ access: "deny", path: { type: "path", path: "/a" }, until: "tomorrow" }] } },
  entry({ type: "path", path: "/a" }, "execute"),
  entry({ type: "path" }),
  entry({ type: "device", path: "/dev/x" }),
  entry({ type: "glob_pattern", pattern: "*", path: "/a" }),
  entry(special({ kind: "project_roots", subpath: null, name: "x" })),
  entry(special({ kind: "root", subpath: "etc" })),
  entry(special({ kind: "unknown" })),
  entry(special({ kind: "home" })),
];
const profile = Schema.decodeUnknownOption(
  Codex.PermissionsRequestApprovalParams__RequestPermissionProfile,
);
const decisions = ["accept", "acceptForSession", "decline", "cancel"].map((decision) => ({
  decision,
  permissions: { fileSystem: { write: ["/a"] } },
}));
const questions = [{ id: "color" }, { id: " size " }, { id: "" }];
const answers = [
  {},
  { color: "red" },
  { color: ["red", "blue"], size: 3, "question-3": true },
  { color: null, unknown: "x" },
  { color: { nested: [1, "two"] } },
];
// As the adapter names the questions when it shows them.
const native = new Map([["color", "color"], ["size", " size "], ["question-3", ""]]);

const modes = ["approval-required", "auto-accept-edits", "auto", "full-access"];
const policies = [
  ...modes.map((runtimeMode) => ({ runtimeMode })),
  ...modes.map((runtimeMode) => ({
    runtimeMode,
    workspace: { folders: [], extraRoots: ["/one", "/two", "/one"] },
  })),
  { runtimeMode: "auto", approvalPolicy: null, sandboxPolicy: null },
  { runtimeMode: "auto", approvalPolicy: "never" },
  {
    runtimeMode: "approval-required",
    sandboxPolicy: { type: "workspaceWrite", writableRoots: ["/two", "/three"], networkAccess: true },
    workspace: { folders: [], extraRoots: ["/one", "/two"] },
  },
];
const models = [
  {
    slug: "gpt-known",
    capabilities: {
      optionDescriptors: [{ id: "reasoningEffort", type: "select", currentValue: "low" }],
    },
  },
];
const efforts = [
  { model: "gpt-known" },
  { model: "gpt-known", options: [{ id: "reasoningEffort", value: "high" }] },
  { model: "gpt-other" },
  { model: "gpt-6-astra" },
  { model: "openai.gpt-6-astra" },
  { model: "openai/gpt-6-astra" },
  { model: "gpt-6-astra-mini" },
  { model: "GPT-6-Astra" },
  { model: "gpt-6-astra", options: [{ id: "reasoningEffort", value: "high" }] },
];

const run = (effect) => JSON.parse(JSON.stringify(Effect.runSync(effect)));
fs.mkdirSync(`${crate}tests/fixtures`, { recursive: true });
fs.writeFileSync(
  `${crate}tests/fixtures/requests.json`,
  `${JSON.stringify(
    {
      commands: cases(commands, Adapter.codexCommandApprovalPrompt),
      changes: cases(changes, Adapter.codexFileChangeApprovalPrompt),
      permissions: cases(permissions, (input) => ({
        kind: Adapter.providerRequestKindFromPermissions(input),
        prompt: Adapter.codexPermissionsApprovalPrompt(input) ?? null,
      })),
      asked: cases(asked, (input) => {
        const known = profile(input);
        return known._tag === "Some" ? known.value : null;
      }),
      decisions: cases(decisions, Adapter.permissionsResponseFromDecision),
      questions,
      answers: cases(answers, (input) => Adapter.toCodexUserInputAnswers(input, native)),
      policies: cases(policies, (input) => ({
        turn: run(Adapter.codexTurnPermissions(input)),
        load: run(Adapter.codexLoadPermissions(input)),
      })),
      models,
      efforts: cases(efforts, (input) => Adapter.codexReasoningEffort(models, input)),
    },
    null,
    1,
  )}\n`,
);

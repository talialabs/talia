// Writes expected/codex_setup.json: what the web app makes of a Codex that the server installs and
// runs (`CodexSetupSection`, its logic, `AddCodexAccountDialog`, the mode change of
// `ProviderSettingsPanel`, `usesChatGptSharing`). Run from the web app's own code. Needs
// `. scripts/upstream-env.sh`, then `node codex_setup.mjs`.
import { writeFileSync } from "node:fs";
import { source } from "./web.mjs";
import { stripTypeScriptTypes } from "node:module";

const SECTION = source("apps/web/src/components/settings/CodexSetupSection.tsx");
const LOGIC = source("apps/web/src/components/settings/CodexSetupSection.logic.ts");
const DIALOG = source("apps/web/src/components/settings/AddCodexAccountDialog.tsx");
const PANEL = source("apps/web/src/components/settings/ProviderSettingsPanel.tsx");
const LIMITS = source("packages/shared/src/usageLimits.ts");

/** The source from `from` up to `to`, which must both be there. */
function between(text, from, to) {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start + from.length);
  if (start < 0 || end < 0) throw new Error(`not in the web app: ${from} … ${to}`);
  return text.slice(start, end);
}

/** A piece of TypeScript, run with `names` in reach; `body` says what comes out. */
function run(typescript, names, body) {
  const code = stripTypeScriptTypes(`function piece(${names.join(", ")}) {\n${typescript}\n${body}\n}`);
  return new Function(`${code}\nreturn piece;`)();
}

const functionOf = (text, name, to) =>
  between(text, `function ${name}`, to).replace(/\bexport\s*$/, "");

const readMode = run(functionOf(LOGIC, "readCodexSetupMode", "\n/**"), [], "return readCodexSetupMode;")();
const settle = run(
  `const RUNNING_INSTALL_PHASES = ${between(LOGIC, "new Set(", ";")};
   ${functionOf(LOGIC, "settleProviderInstall", "\n}\n")}\n}`,
  [],
  "return settleProviderInstall;",
)();
const sharing = run(
  `${functionOf(LIMITS, "usesChatGptSharing", "\n}\n")}\n}`,
  [],
  "return usesChatGptSharing;",
)();

/** The object the panel saves when the way of having Codex changes. */
const changed = run("", ["instance", "setupMode"], `return (${between(
  PANEL,
  "actions.enableInstance(instanceId, {\n                ...instance,",
  "\n              })\n            }",
).replace("actions.enableInstance(instanceId, ", "")}});`);

const updateOf = run("", ["installation"], `
  const installed = installation?.installedVersion != null;
  ${between(SECTION, "const updateAvailable =", "const finishingSignIn")}
  return updateAvailable;`);

const activeOf = run("", ["installation"], `
  ${between(SECTION, "const installActive =", "const authActive")}
  return installActive;`);

/** The words while an install runs: the branches of `runtimeDescription` before the installed one. */
const phrases = between(SECTION, "const runtimeDescription =", ") : installed ? (")
  .replace("const runtimeDescription =", "");
const wordsOf = run("", ["installation", "megabytes", "gt"], `
  return (${phrases.trim()}) : null);`);
const gt = (strings, ...holes) =>
  strings.reduce((out, part, i) => out + part + (i < holes.length ? Object.values(holes[i])[0] : ""), "");
const megabytes = new Intl.NumberFormat("en-US", JSON.parse(
  between(SECTION, "const megabytes = new Intl.NumberFormat(useFormattingLocale(), {", "});")
    .replace("const megabytes = new Intl.NumberFormat(useFormattingLocale(), ", "")
    .replace(/(\w+):/g, '"$1":')
    .replace(/,\s*$/, "") + "}",
));

const state = (more) => ({
  driver: "codex",
  operationId: "op-1",
  phase: "idle",
  downloadedBytes: 0,
  totalBytes: null,
  version: null,
  installedVersion: null,
  message: null,
  ...more,
});

const installs = [
  state({}),
  state({ phase: "downloading" }),
  state({ phase: "downloading", downloadedBytes: 1_250_000 }),
  state({ phase: "downloading", downloadedBytes: 41_960_000, totalBytes: 98_000_000 }),
  state({ phase: "downloading", downloadedBytes: 1_234_567_890, totalBytes: 2_000_000_000 }),
  state({ phase: "extracting" }),
  state({ phase: "verifying" }),
  state({ phase: "failed", message: "no space" }),
  state({ phase: "succeeded", installedVersion: "1.2.0", version: "1.2.0", source: "managed" }),
  state({ installedVersion: "1.2.0", version: "1.3.0", source: "managed" }),
  state({ installedVersion: "1.2.0", version: "1.3.0", source: "local" }),
  state({ installedVersion: "1.2.0", version: "1.3.0" }),
  state({ installedVersion: "1.2.0", version: null }),
  state({ installedVersion: null, version: "1.3.0" }),
].map((one) => ({
  state: one,
  active: activeOf(one),
  update: updateOf(one),
  words: wordsOf(one, megabytes, gt) || null,
}));

const started = [
  state({ phase: "downloading" }),
  state({ phase: "succeeded", installedVersion: "1.2.0" }),
  state({ phase: "idle" }),
  state({ phase: "failed" }),
];
const current = [
  null,
  state({ phase: "verifying" }),
  state({ phase: "succeeded", installedVersion: "1.2.0" }),
  state({ phase: "succeeded", installedVersion: "1.2.0", operationId: "op-2" }),
  state({ phase: "failed", installedVersion: "1.2.0" }),
  state({ phase: "cancelled", installedVersion: "1.2.0" }),
  state({ phase: "idle" }),
];
const settles = started.flatMap((from) =>
  current.map((now) => ({ started: from, current: now, ready: settle(from, now) ?? null })),
);

const modes = [
  { driver: "codex" },
  { driver: "codex", config: {} },
  { driver: "codex", config: { setupMode: "existing", binaryPath: "/usr/bin/codex" }, enabled: false },
  { driver: "codex", displayName: "Work", config: { setupMode: "managed", enabled: false } },
  { driver: "codex", config: { setupMode: "Managed" } },
].map((entry) => ({
  entry,
  mode: readMode(entry.config),
  managed: changed(entry, "managed"),
  existing: changed(entry, "existing"),
}));

const accounts = ["Personal", "  Work  "].map((typed) => ({
  typed,
  entry: run("", ["name", "CODEX_DRIVER_KIND"], `
    const displayName = ${between(DIALOG, "`ChatGPT - ", ";")};
    return ({ ${between(DIALOG, "driver: CODEX_DRIVER_KIND,", "\n            },")} });`)(typed, "codex"),
}));

const connected = [
  undefined,
  { auth: { status: "unauthenticated" } },
  { auth: { status: "authenticated" } },
  { auth: { status: "authenticated", subscriptionSharing: false } },
  { auth: { status: "authenticated", subscriptionSharing: true } },
  { auth: { status: "unknown", subscriptionSharing: true } },
].map((provider) => ({ provider: provider ?? null, connected: sharing(provider) }));

writeFileSync(
  new URL("./expected/codex_setup.json", import.meta.url),
  `${JSON.stringify({ installs, settles, modes, accounts, connected }, null, 1)}\n`,
);

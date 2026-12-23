// Writes expected/updates.json: what the redesigned web app's own code says about an old server
// (version mismatch, release tracks, the command to copy) and about the updates of the agents'
// programs (the card's advisory and button, "Update all", the sidebar's pill, the message after).
// Needs `. scripts/upstream-env.sh`, then `node updates.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const read = (path) => git("show", `${WEB}:${path}`).toString("utf8");
const functionOf = (source, name) =>
  source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0].replace(/^(export )?/, "export ");
const constantOf = (source, name) =>
  source.match(new RegExp(`^(export )?const ${name}\\b[\\s\\S]*?\\n}( as const)?;\\n`, "m"))[0];

// The strings of `gt-react`, in English.
const gt = `
const filled = (value) => (value !== null && typeof value === "object" ? Object.values(value)[0] : value);
const msg = (text, ...values) =>
  Array.isArray(text) ? text.reduce((all, part, i) => all + part + (i < values.length ? filled(values[i]) : ""), "") : text;
const part = msg;
const plural = ({ count }, forms) => (count === 1 ? forms.one : forms.other);
const mSource = (text) => text;
const getLocale = () => "en";
const formatConjunctionList = (items) => new Intl.ListFormat("en").format(items);
`;

const dir = mkdtempSync(join(tmpdir(), "updates-"));
try {
  mkdirSync(join(dir, "src"));
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  writeFileSync(join(dir, "src/semver.ts"), read("packages/shared/src/semver.ts"));
  const skew = read("apps/web/src/versionSkew.ts");
  const release = read("packages/shared/src/cliRelease.ts");
  writeFileSync(
    join(dir, "src/server.ts"),
    [
      'import { compareSemverVersions, parseSemver } from "./semver.ts";\n',
      gt,
      'const APP_VERSION = "";\n',
      functionOf(skew, "normalizeVersion"),
      functionOf(skew, "versionCore"),
      functionOf(skew, "resolveVersionMismatch"),
      functionOf(skew, "manualServerUpdateCommand"),
      functionOf(release, "cliReleaseChannelOf"),
      functionOf(release, "crossesReleaseTrack"),
    ].join(""),
  );
  const names = read("packages/contracts/src/model.ts").match(/^export const PROVIDER_DISPLAY_NAMES[\s\S]*?\n};\n/m)[0];
  const drivers = Object.fromEntries(
    [...names.matchAll(/\[(\w+)(?:\.make\("(\w+)"\))?\]: "([^"]+)"/g)].map(([, constant, made, label]) => [
      made ?? { CODEX_DRIVER_KIND: "codex", CLAUDE_DRIVER_KIND: "claudeAgent", CURSOR_DRIVER_KIND: "cursor",
        GROK_DRIVER_KIND: "grok", FX_DRIVER_KIND: "fx", KIRO_DRIVER_KIND: "kiro", MUSE_DRIVER_KIND: "muse",
        ACP_REGISTRY_DRIVER_KIND: "acpRegistry", PI_DRIVER_KIND: "pi", OPENCODE_DRIVER_KIND: "opencode" }[constant],
      label,
    ]),
  );
  const logic = read("apps/web/src/components/ProviderUpdateLaunchNotification.logic.ts");
  const status = read("apps/web/src/components/settings/providerStatus.ts");
  const body = logic
    .slice(logic.indexOf("const PROVIDER_UPDATE_SUCCESS_VISIBLE_MS"))
    .replace(/^function getFailedProviderUpdateDescription/m, "function getFailedProviderUpdateDescription");
  writeFileSync(
    join(dir, "src/provider.ts"),
    [
      gt,
      `const PROVIDER_DISPLAY_NAMES = ${JSON.stringify(drivers)};\n`,
      "const defaultInstanceIdForDriver = (driver) => driver;\n",
      'const isAtomCommandInterrupted = () => false;\n',
      "const squashAtomCommandFailure = (result) => result.error;\n",
      "const thrownErrorMessage = (error) => error.message;\n",
      "const reuseProvidersIgnoringCheckedAt = (previous, providers) => providers;\n",
      body,
      constantOf(status, "COMPATIBILITY_TITLES"),
      functionOf(status, "getProviderVersionLabel"),
      functionOf(status, "getProviderVersionAdvisoryPresentation"),
      status.match(/^const MISSING_PLATFORM_PACKAGE.*\n/m)[0],
      functionOf(status, "getProviderReinstallCommand"),
    ].join(""),
  );
  const server = await import(join(dir, "src/server.ts"));
  const provider = await import(join(dir, "src/provider.ts"));

  const versions = ["", "0.1.16", "0.1.17", "0.1.18", "0.2.0", "0.1.17-nightly.20261201.1",
    "0.1.17-nightly.20261222.4", "0.1.16-nightly.20261201.1", "0.1.17-preview.20261222.1", "0.1.17+build",
    "v0.1.16", "1.0", "custom", " 0.1.16 "];
  const mismatches = [];
  const tracks = [];
  for (const from of versions) {
    for (const app of ["0.1.17", "0.1.17-nightly.20261222.4", "custom"]) {
      mismatches.push({ server: from, app, behind: server.resolveVersionMismatch(from, app) !== null });
      if (from !== "") tracks.push({ from, to: app, crosses: server.crossesReleaseTrack(from, app) });
    }
  }
  const commands = [undefined, { kind: "npx" }, { kind: "pnpm-dlx" }, { kind: "bunx" },
    { kind: "npm-global", prefix: "/opt/it's here" },
    { kind: "t3-launcher", launcher: "/home/a/bin/t3", baseDir: "/home/a/.base" }]
    .map((installation) => ({ target: "0.1.17", installation: installation ?? null,
      command: server.manualServerUpdateCommand("0.1.17", installation) }));

  const made = (driver, instance, extra = {}) => ({
    instanceId: instance, driver, enabled: true, installed: true, status: "ready", version: "1.0.0",
    checkedAt: "2026-12-21T12:00:00.000Z", ...extra,
  });
  const newer = (extra = {}) => ({ status: "behind_latest", currentVersion: "1.0.0", latestVersion: "1.2.0",
    updateCommand: "npm i -g agent", canUpdate: true, message: null, ...extra });
  const compat = (extra) => ({ status: "supported", latestVersionStatus: "supported",
    recommendedVersion: null, recommendedRange: null, message: null, ...extra });
  const cards = [];
  const advisories = [undefined, newer(), newer({ canUpdate: false }), newer({ latestVersion: null }),
    newer({ message: "Newer one out." }), newer({ canInstallVersion: true }),
    { ...newer(), status: "current" }, { ...newer(), status: "unknown" }];
  const compats = [undefined, compat({}), compat({ status: "graceful" }),
    compat({ status: "unsupported", message: "Too old.", recommendedVersion: "2.0.0" }),
    compat({ status: "broken", recommendedRange: ">=2" }),
    compat({ latestVersionStatus: "broken" })];
  for (const versionAdvisory of advisories) {
    for (const compatibilityAdvisory of compats) {
      for (const extra of [{}, { enabled: false },
        { status: "error", version: null, message: "Missing optional dependency of the platform." }]) {
        const one = made("codex", "codex", { versionAdvisory, compatibilityAdvisory, ...extra });
        const shown = provider.getProviderVersionAdvisoryPresentation(
          one.versionAdvisory, one.compatibilityAdvisory, one.enabled);
        const reinstall = one.enabled && !shown ? provider.getProviderReinstallCommand(one) : null;
        const advisory = shown ?? (reinstall === null ? null : {
          title: "Reinstall needed",
          detail: "This installation is missing files it needs to start. Reinstall it to fix it.",
          updateCommand: reinstall, emphasis: "strong", targetVersion: null,
        });
        // As `ProviderSettingsPanel` and the card decide whether there is a button.
        const candidate = provider.isProviderSettingsUpdateCandidate(one) ||
          provider.getProviderReinstallCommand(one) !== null;
        const installable = Boolean(one.compatibilityAdvisory?.message) &&
          Boolean(one.compatibilityAdvisory?.recommendedVersion) && one.versionAdvisory?.canInstallVersion === true;
        const button = advisory !== null && (advisory.targetVersion ? installable : candidate);
        cards.push({ provider: one, shown: advisory, button });
      }
    }
  }

  const clicks = [
    [], [made("codex", "codex", { versionAdvisory: newer() })],
    [made("codex", "codex", { versionAdvisory: newer() }), made("codex", "two", { versionAdvisory: newer() })],
    [made("codex", "codex", { versionAdvisory: newer() }),
      made("codex", "two", { versionAdvisory: newer({ updateCommand: "other" }) })],
    [made("codex", "codex", { versionAdvisory: newer() }), made("codex", "two", { versionAdvisory: newer({ canUpdate: false }) })],
    [made("codex", "work", { versionAdvisory: newer() }),
      made("codex", "home", { versionAdvisory: newer(), checkedAt: "2026-12-22T12:00:00.000Z" }),
      made("claudeAgent", "claudeAgent", { versionAdvisory: newer() })],
    [made("claudeAgent", "claudeAgent", { versionAdvisory: newer(), updateState: { status: "running" } })],
    [made("claudeAgent", "claudeAgent", { enabled: false, versionAdvisory: newer() })],
  ].map((providers) => ({
    providers,
    instances: provider.reuseProviderUpdateCandidates(null, providers).map((one) => one.instanceId),
  }));

  const state = (status, at, message = null) => ({ updateState: { status, startedAt: at, finishedAt: at, message, output: null } });
  const at = (hour) => `2026-12-21T${hour}:00:00.000Z`;
  const running = { updateState: { status: "running", startedAt: at("12"), finishedAt: null, message: "Downloading", output: null } };
  const done = (driver, extra) => made(driver, driver, { versionAdvisory: newer(), ...extra });
  const pillLists = [
    [], [done("codex", running)], [done("codex", running), done("claudeAgent", running)],
    [done("codex", state("failed", at("13"), "npm failed."))], [done("codex", state("failed", at("13")))],
    [done("codex", state("failed", at("13"))), done("claudeAgent", state("failed", at("14"), "No."))],
    [done("codex", state("unchanged", at("13")))],
    [done("codex", state("unchanged", at("13"))), done("claudeAgent", state("unchanged", at("13")))],
    [done("codex", state("succeeded", at("13")))],
    [done("codex", { ...state("succeeded", at("13"), "Restart it."), installedVersion: "1.2.0" })],
    [done("codex", state("succeeded", at("13"))), done("claudeAgent", state("succeeded", at("13")))],
    [done("codex", state("failed", at("13"))), done("claudeAgent", state("succeeded", at("14")))],
    [done("codex", state("succeeded", at("13"))), done("claudeAgent", state("failed", at("13")))],
    [done("codex", state("failed", at("10")))],
  ];
  const pills = [];
  for (const providers of pillLists) {
    const view = (dismissed) => {
      const said = provider.getProviderUpdateSidebarPillView(providers,
        { visibleAfterIso: at("12"), dismissedKeys: new Set(dismissed) });
      return said === null ? null : { tone: said.tone, title: said.title, description: said.description,
        keys: said.dismissKeys ?? [], passes: said.dismissAfterVisibleMs !== undefined };
    };
    const first = view([]);
    pills.push({ providers, after: at("12"), dismissed: [], view: first });
    if (first?.keys.length) pills.push({ providers, after: at("12"), dismissed: first.keys, view: view(first.keys) });
  }

  const answered = (driver, extra) => ({ driver, instance: driver, machine: "Box",
    answer: { providers: [made(driver, driver, extra)] } });
  const summaries = [
    [], [answered("codex", state("succeeded", at("13")))],
    [answered("codex", state("succeeded", at("13"))), answered("claudeAgent", state("succeeded", at("13")))],
    [answered("codex", { ...state("succeeded", at("13"), "Restart it."), installedVersion: "1.2.0" })],
    [answered("codex", state("failed", at("13"), "npm failed."))],
    [answered("codex", state("unchanged", at("13")))],
    [answered("codex", state("failed", at("13"))), answered("claudeAgent", state("succeeded", at("13")))],
    [{ driver: "codex", instance: "codex", machine: "Box",
      error: { _tag: "ServerProviderUpdateError", provider: "codex", reason: "Busy." } },
      { driver: "pi", instance: "pi", machine: "Box", answer: { providers: [] } }],
  ].map((runs) => {
    const view = provider.getProviderUpdateRunToastView(runs.map((run) => ({
      machineLabel: run.machine, driver: run.driver, instanceId: run.instance,
      result: run.error
        ? { _tag: "Failure", error: { message: `Provider update failed for ${run.error.provider}: ${run.error.reason}` } }
        : { _tag: "Success", value: run.answer },
    })));
    return { runs, view };
  });

  writeFileSync(
    new URL("./expected/updates.json", import.meta.url),
    `${JSON.stringify({ mismatches, tracks, commands, cards, clicks, pills, summaries })}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}

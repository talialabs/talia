// Writes expected/provider_setup.json: what the web app's "Runtime" row of a provider that can be
// installed says and offers (`ProviderSetupSection`, `getProviderVersionLabel`), run from the web
// app's own code. Needs `. scripts/upstream-env.sh`, then `node provider_setup.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const SECTION = source("apps/web/src/components/settings/ProviderSetupSection.tsx");
const STATUS = source("apps/web/src/components/settings/providerStatus.ts");

/** The source from `from` up to `to`, which must both be there. */
function between(text, from, to) {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start + from.length);
  if (start < 0 || end < 0) throw new Error(`not in the web app: ${from} … ${to}`);
  return text.slice(start, end);
}

const OFFERED = between(
  SECTION,
  "!installActive &&\n            provider.setup?.canInstall &&\n            !usesCustomBinary &&",
  "? (\n            <div className=\"flex shrink-0 items-center gap-1.5\">",
);

const PROGRAM = `
const gt = (strings: TemplateStringsArray, ...values: Record<string, unknown>[]) =>
  strings.reduce((all, part, i) => all + (i ? String(Object.values(values[i - 1]!)[0]) : "") + part, "");

export ${between(STATUS, "function getProviderVersionLabel", "\n}\n")}
}

export function row({ provider, installation, binaryPath, enabled, managedRuntime, name, environmentLabel }: any) {
  ${between(SECTION, "const installActive =", "const signedIn =")}
  const installedVersionLabel = getProviderVersionLabel(installation?.installedVersion);
  ${between(SECTION, "const runtimeDescription =", "const installButtonLabel =")}
  ${between(SECTION, "const installButtonLabel =", "const hasUpdateAvailable =")}
  return {
    description: runtimeDescription,
    offered: Boolean(${OFFERED}),
    words: installButtonLabel,
  };
}

export function panel(installation: any, name: string) {
  const megabytes = new Intl.NumberFormat("en-US", { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  ${between(SECTION, "const isDownloading = installation.phase", "const meterValue =")}
  return { title: phaseTitle, size: sizeMetric, percent };
}
`;

const state = (more) => ({
  phase: "idle",
  operationId: null,
  downloadedBytes: 0,
  totalBytes: null,
  version: null,
  installedVersion: null,
  message: null,
  ...more,
});
const INSTALLS = [
  null,
  state({}),
  state({ totalBytes: 61_200_001 }),
  state({ totalBytes: 0 }),
  state({ phase: "downloading", operationId: "one", downloadedBytes: 1_250_000, totalBytes: 61_200_000 }),
  state({ phase: "extracting", operationId: "one" }),
  state({ phase: "verifying", operationId: "one" }),
  state({ phase: "failed", message: "No room." }),
  state({ phase: "cancelled" }),
  state({ phase: "installed", installedVersion: "2.1.0", version: "2.1.0" }),
  state({ phase: "installed", installedVersion: "2.1.0", version: "2.2.0" }),
  state({ installedVersion: "stable" }),
  state({ installedVersion: "agy_acp_server_20260102_3" }),
  state({ installedVersion: "agy_acp_server_20260102_3_rc1", version: "x" }),
];
const FACTS = [];
for (const [driver, name, managed] of [
  ["claudeAgent", "Claude Code", false],
  ["codex", "Codex", false],
  ["antigravity", "Antigravity", true],
]) {
  for (const installed of [false, true]) {
    for (const canInstall of [false, true]) {
      FACTS.push({ driver, name, managed, installed, canInstall, enabled: true, custom: false, place: "devbox" });
    }
  }
}
for (const [installed, enabled] of [[false, true], [false, false], [true, true]]) {
  FACTS.push({
    driver: "antigravity", name: "Antigravity", managed: true, installed, canInstall: true, enabled,
    custom: true, place: "devbox",
  });
}
const VERSIONS = [
  null, "", "1.2.3", "v1", "stable", "agy_acp_server_20260102_3", "agy_acp_server_20260102_3_rc_1",
  "agy_acp_server_2026010_3", "agy_acp_server_20260102_x", "agy_acp_server_20260102_3_",
];
const DOWNLOADS = [
  [0, null], [50_000, null], [149_999, 1_000_000], [1_250_000, 61_200_000], [999_950_000, 1_234_567_890],
  [70_000_000, 61_200_000], [5, 0],
];

await withPackages(async (dir) => {
  const at = join(dir, "packages/client-runtime");
  writeFileSync(join(at, "web_provider_setup.ts"), PROGRAM);
  const web = await import(pathToFileURL(join(at, "web_provider_setup.ts")).href);
  const rows = FACTS.flatMap((of) =>
    INSTALLS.map((install) => ({
      of,
      install,
      ...web.row({
        provider: { installed: of.installed, driver: of.driver, setup: { canInstall: of.canInstall } },
        installation: install,
        binaryPath: of.custom ? "/opt/agy" : undefined,
        enabled: of.enabled,
        managedRuntime: of.managed,
        name: of.name,
        environmentLabel: of.place,
      }),
    })),
  );
  const running = [
    ...DOWNLOADS.map(([downloadedBytes, totalBytes]) => state({ phase: "downloading", downloadedBytes, totalBytes })),
    state({ phase: "extracting" }),
    state({ phase: "verifying" }),
  ];
  const out = {
    rows,
    versions: VERSIONS.map((version) => ({ version, label: web.getProviderVersionLabel(version) })),
    progress: running.map((install) => ({ install, ...web.panel(install, "Claude Code") })),
  };
  writeFileSync(new URL("expected/provider_setup.json", import.meta.url), `${JSON.stringify(out)}\n`);
});

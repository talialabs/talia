// Lays out the installations of layouts.json in a temporary folder and records
// into expected-installs.json which update command upstream offers for each.
//
//   . scripts/upstream-env.sh
//   node crates/talia-maintenance/tests/upstream/make-installs.mjs
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");
const server = NodePath.join(upstream, "apps/server");
const require = NodeModule.createRequire(NodePath.join(server, "package.json"));
const load = (path) => import(NodeURL.pathToFileURL(path).href);
const dependency = (name) => load(require.resolve(name));
const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));

const Effect = await dependency("effect/Effect");
const NodeServices = await dependency("@effect/platform-node/NodeServices");
const FetchHttpClient = await dependency("effect/http/FetchHttpClient");
const Resolver = await load(
  NodePath.join(upstream, "packages/provider-core/src/server/maintenanceResolver.ts"),
);
const Claude = await load(NodePath.join(server, "src/provider/Drivers/ClaudeMaintenance.ts"));
const Fx = await load(NodePath.join(upstream, "packages/provider-fx/src/server/maintenance.ts"));
const Pi = await load(NodePath.join(upstream, "packages/provider-pi/src/server/maintenance.ts"));
const Muse = await load(NodePath.join(upstream, "packages/provider-muse/src/server/maintenance.ts"));
const LatestVersions = await load(
  NodePath.join(upstream, "packages/provider-core/src/server/ProviderLatestVersions.ts"),
);
const HttpClient = await dependency("effect/http/HttpClient");
const HttpClientResponse = await dependency("effect/http/HttpClientResponse");

// The drivers' definitions that upstream does not export, as their files have them.
const codexHome = (path) => {
  const match = /^(.*)\/packages\/standalone\//is.exec(path);
  return match ? match[1] || "/" : null;
};
const codex = (sharedHome) =>
  Resolver.makePackageManagedProviderMaintenanceResolver({
    provider: "codex",
    npmPackageName: "@openai/codex",
    mise: { tool: "codex" },
    nativeUpdate: {
      args: ["update"],
      isCommandPath: (path) => codexHome(path) !== null,
      requiresCommandPath: true,
      env: (context) => ({
        CODEX_HOME:
          codexHome(context.realCommandPath) ?? codexHome(context.resolvedCommandPath) ?? sharedHome,
      }),
    },
  });
const opencodeNative = (path) =>
  Resolver.normalizeCommandPath(path).endsWith("/.opencode/bin/opencode");
const opencode = Resolver.makePackageManagedProviderMaintenanceResolver({
  provider: "opencode",
  npmPackageName: "opencode-ai",
  nativeUpdate: {
    args: ["upgrade", "--method", "curl"],
    isCommandPath: opencodeNative,
    requiresCommandPath: true,
  },
  mise: { tool: "opencode", upgrade: false },
});

// Antigravity's resolver is not exported: its functions are cut out of the
// driver as it stands.
const fromUpstream = (path) => NodeURL.pathToFileURL(NodePath.join(upstream, path)).href;
const driver = NodeFS.readFileSync(
  NodePath.join(server, "src/provider/Drivers/AntigravityDriver.ts"),
  "utf8",
);
const cut = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "agy-"));
NodeFS.writeFileSync(
  NodePath.join(cut, "agy.ts"),
  `import * as Effect from "${NodeURL.pathToFileURL(require.resolve("effect/Effect")).href}";
import {
  homebrewOwnershipFromCommandPath,
  isNixStoreCommandPath,
  makeManualOnlyProviderMaintenanceCapabilities,
  makeProviderMaintenanceCapabilities,
  normalizeCommandPath,
} from "${fromUpstream("packages/provider-core/src/server/maintenanceResolver.ts")}";
import { isLauncherExecutable } from "${fromUpstream("apps/server/src/provider/localBinaryProbe.ts")}";
const DRIVER = "antigravity";
${driver.slice(
  driver.indexOf("const manualAntigravityMaintenance"),
  driver.indexOf("interface AntigravityActiveObservation"),
)}
export { resolveAntigravityPathMaintenance };
`,
);
const Antigravity = await load(NodePath.join(cut, "agy.ts"));
const FileSystem = await dependency("effect/FileSystem");
const Path = await dependency("effect/Path");

const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "layouts.json"), "utf8"));
const expected = {};
for (const layout of cases) {
  const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "layout-")));
  for (const [file, text] of Object.entries(layout.files)) {
    const path = NodePath.join(root, file);
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.writeFileSync(path, text.replaceAll("ROOT", root), { mode: 0o755 });
  }
  for (const [link, target] of Object.entries(layout.links ?? {})) {
    const path = NodePath.join(root, link);
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.symlinkSync(NodePath.join(root, target), path);
  }
  const env = {
    PATH: layout.path.map((folder) => NodePath.join(root, folder)).join(":"),
    HOME: NodePath.join(root, "home"),
    ...Object.fromEntries(
      Object.entries(layout.env ?? {}).map(([name, value]) => [name, value.replaceAll("ROOT", root)]),
    ),
  };
  process.env.HOME = env.HOME;
  const options = {
    binaryPath: layout.driver === "claudeAgent" ? "claude" : layout.driver,
    env,
  };
  const resolvers = () => ({
    codex: codex(NodePath.join(env.HOME, ".codex")),
    opencode,
    fx: Fx.makeFxMaintenance(Effect.succeed("2.0.0")),
    pi: Pi.PiMaintenanceResolver,
    muse: Muse.museMaintenance,
  });
  const agy = Effect.gen(function* () {
    return yield* Antigravity.resolveAntigravityPathMaintenance({
      executablePath: NodePath.join(root, layout.binary ?? ""),
      latestVersion: null,
      lookupLatestVersion: Effect.succeed("2.0.0"),
      env,
      platform: process.platform,
      userHome: env.HOME,
      fileSystem: yield* FileSystem.FileSystem,
      path: yield* Path.Path,
    });
  });
  const resolve =
    layout.driver === "antigravity"
      ? agy
      : layout.driver === "claudeAgent"
      ? Effect.flatMap(Claude.makeClaudeMaintenanceResolution(options), (resolution) => resolution())
      : Resolver.resolveProviderMaintenanceCapabilitiesEffect(resolvers()[layout.driver], options);
  const capabilities = await Effect.runPromise(
    resolve.pipe(
      Effect.scoped,
      Effect.provide(NodeServices.layer),
      Effect.provide(FetchHttpClient.layer),
    ),
  );
  const update = capabilities.update;
  const relative = (text) => text.replaceAll(root, "ROOT");
  if (layout.driver === "muse") {
    // The note of an installed 1.4.4-R2 when every channel names 1.4.4-R10.
    const asked = [];
    const client = HttpClient.make((request) => {
      asked.push(request.url);
      const answer = new Response(JSON.stringify({ version: "1.4.4-R10" }));
      return Effect.succeed(HttpClientResponse.fromWeb(request, answer));
    });
    const snapshot = await Effect.runPromise(
      Effect.gen(function* () {
        return yield* Muse.enrichMuseSnapshot({
          snapshot: {
            driver: "muse",
            enabled: true,
            installed: true,
            version: "1.4.4-R2",
            checkedAt: "1970-01-01T00:00:00.000Z",
          },
          maintenanceCapabilities: capabilities,
          enableProviderUpdateChecks: true,
          environment: env,
        }).pipe(
          Effect.provideService(HttpClient.HttpClient, client),
          Effect.provideService(
            LatestVersions.ProviderLatestVersions,
            yield* LatestVersions.make(),
          ),
        );
      }).pipe(Effect.scoped),
    );
    const variables = Object.entries(update?.env ?? {})
      .filter(([name]) => name.startsWith("MUSE_"))
      .sort();
    expected[layout.name] = JSON.parse(
      relative(
        JSON.stringify({
          asked,
          advisory: { ...snapshot.versionAdvisory, checkedAt: "1970-01-01T00:00:00.000Z" },
          update: update && {
            executable: update.executable,
            args: update.args,
            lockKey: update.lockKey,
            variables: Object.fromEntries(variables),
          },
        }),
      ),
    );
    NodeFS.rmSync(root, { recursive: true, force: true });
    continue;
  }
  if (layout.driver === "antigravity") {
    // The note of an installed 1.0.0 when the channel names 2.0.0.
    const advisory = Resolver.createProviderVersionAdvisory({
      driver: "antigravity",
      currentVersion: "1.0.0",
      latestVersion: "2.0.0",
      checkedAt: "1970-01-01T00:00:00.000Z",
      maintenanceCapabilities: capabilities,
    });
    expected[layout.name] = JSON.parse(
      relative(JSON.stringify({ advisory, lockKey: update?.lockKey ?? null })).replaceAll(
        root.toLowerCase(),
        "ROOT",
      ),
    );
    NodeFS.rmSync(root, { recursive: true, force: true });
    continue;
  }
  if (layout.driver === "fx" || layout.driver === "pi") {
    // The whole note, as it reads when the newest release is 2.0.0.
    const asked =
      update !== null ||
      capabilities.lookupLatestVersion !== undefined ||
      capabilities.packageName !== null;
    const advisory = Resolver.createProviderVersionAdvisory({
      driver: layout.driver,
      currentVersion: "1.0.0",
      latestVersion: asked ? "2.0.0" : null,
      checkedAt: "1970-01-01T00:00:00.000Z",
      maintenanceCapabilities: capabilities,
    });
    expected[layout.name] = JSON.parse(relative(JSON.stringify(advisory)));
    NodeFS.rmSync(root, { recursive: true, force: true });
    continue;
  }
  // The command that installs one chosen version instead of the newest.
  const chosen = update && Resolver.makeTargetedProviderUpdateAction(capabilities, "1.5.0");
  expected[layout.name] = update
    ? {
        chosen: chosen && {
          command: relative(chosen.command),
          args: chosen.args.map(relative),
        },
        command: relative(update.command),
        executable: relative(update.executable),
        args: update.args.map(relative),
        // npm's key names the prefix in lower case.
        lockKey: update.lockKey.replaceAll(root.toLowerCase(), "ROOT"),
      }
    : null;
  NodeFS.rmSync(root, { recursive: true, force: true });
}
NodeFS.rmSync(cut, { recursive: true, force: true });
// The order of Muse's versions, which semver alone would get wrong.
const pairs = [
  ["1.4.4-R2", "1.4.4-R10"],
  ["1.4.4-R2", "1.4.4-R2"],
  ["1.4.4-R2", "1.4.4-R2.1"],
  ["1.4.4-R2.1", "1.4.4-R3"],
  ["1.4.4-R2.0", "1.4.4-R2"],
  ["1.4.4", "1.4.4-R3"],
  ["1.4.4-R3", "1.4.4"],
  ["1.4.4-R3", "1.4.5"],
  ["1.4.5-R1", "1.4.4-R9"],
  ["1.10.0-R1", "1.9.0-R9"],
  ["2.0.0", "1.4.4-R9"],
];
NodeFS.writeFileSync(
  NodePath.join(here, "expected-muse-order.json"),
  `${JSON.stringify(
    pairs.map(([current, latest]) => [
      current,
      latest,
      Math.sign(Muse.compareMuseVersions(current, latest)),
    ]),
  )}\n`,
);
NodeFS.writeFileSync(
  NodePath.join(here, "expected-installs.json"),
  `${JSON.stringify(expected, null, 2)}\n`,
);

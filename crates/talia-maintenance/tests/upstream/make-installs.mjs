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
  });
  const resolve =
    layout.driver === "claudeAgent"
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
  if (layout.driver === "fx") {
    // The whole note, as it reads when the newest release is 2.0.0.
    const asked = update !== null || capabilities.lookupLatestVersion !== undefined;
    const advisory = Resolver.createProviderVersionAdvisory({
      driver: "fx",
      currentVersion: "1.0.0",
      latestVersion: asked ? "2.0.0" : null,
      checkedAt: "1970-01-01T00:00:00.000Z",
      maintenanceCapabilities: capabilities,
    });
    expected[layout.name] = JSON.parse(relative(JSON.stringify(advisory)));
    NodeFS.rmSync(root, { recursive: true, force: true });
    continue;
  }
  expected[layout.name] = update
    ? {
        command: relative(update.command),
        executable: relative(update.executable),
        args: update.args.map(relative),
        // npm's key names the prefix in lower case.
        lockKey: update.lockKey.replaceAll(root.toLowerCase(), "ROOT"),
      }
    : null;
  NodeFS.rmSync(root, { recursive: true, force: true });
}
NodeFS.writeFileSync(
  NodePath.join(here, "expected-installs.json"),
  `${JSON.stringify(expected, null, 2)}\n`,
);

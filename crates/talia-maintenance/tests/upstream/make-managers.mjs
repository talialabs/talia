// Made-up installations of mise, Volta and Vite+, with scripted managers, and
// what upstream's own code offers for each: written into managers.json.
// `tests/it/installs.rs` lays them out again and compares.
//
//   . scripts/upstream-env.sh
//   node crates/talia-maintenance/tests/upstream/make-managers.mjs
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
const HttpClient = await dependency("effect/http/HttpClient");
const HttpClientResponse = await dependency("effect/http/HttpClientResponse");
const core = NodePath.join(upstream, "packages/provider-core/src/server");
const Resolver = await load(NodePath.join(core, "maintenanceResolver.ts"));
const LatestVersions = await load(NodePath.join(core, "ProviderLatestVersions.ts"));
const Claude = await load(NodePath.join(server, "src/provider/Drivers/ClaudeMaintenance.ts"));
const Pi = await load(NodePath.join(upstream, "packages/provider-pi/src/server/maintenance.ts"));
const OpenCode = await load(
  NodePath.join(upstream, "packages/provider-opencode/src/server/driver.ts"),
);
// Codex's definition is not exported; this is its `CodexDriver.ts`.
const codexHome = (path) => /^(.*)\/packages\/standalone\//is.exec(path)?.[1] ?? null;
const codex = Resolver.makePackageManagedProviderMaintenanceResolver({
  provider: "codex",
  npmPackageName: "@openai/codex",
  mise: { tool: "codex" },
  nativeUpdate: {
    args: ["update"],
    isCommandPath: (path) => codexHome(path) !== null,
    requiresCommandPath: true,
  },
});

const HOME_MISE = "home/.local/share/mise";
const script = (body = "") => `#!/bin/sh\n${body}`;
/** A scripted manager: it notes what it was asked and answers by `cases`. */
const manager = (name, cases) =>
  script(
    `echo "${name} $*" >> ROOT/asked\ncase "$*" in\n${cases
      .map(([asked, answer]) => `"${asked}") ${answer} ;;`)
      .join("\n")}\n*) exit 1 ;;\nesac\n`,
  );
const say = (value) => `echo '${typeof value === "string" ? value : JSON.stringify(value)}'`;
const npm = (packageName, latest = "3.0.0") =>
  manager("npm", [
    [`view --global --json ${packageName}@latest version`, say(`"${latest}"`)],
    [
      `outdated -g --prefix ROOT/node --json ${packageName}`,
      say({ [packageName]: { latest: "3.0.0" } }),
    ],
  ]);

/**
 * mise with `tool` installed at `version`, which `mise which` resolves to
 * `which`.
 */
const mise = ({
  tool,
  version = "2.0.0",
  requested = "latest",
  active = true,
  which,
  configured = tool,
  listing = true,
}) => {
  const folder = `ROOT/${HOME_MISE}/installs/${tool}/${version}`;
  const install = { version, install_path: folder, requested_version: requested, active };
  return manager("mise", [
    [`which ${tool}`, say(which ?? `${folder}/bin/${tool}`)],
    ...(listing ? [[`ls --json --installed ${tool}`, say([install])]] : []),
    ["ls --json --installed", say({ node: [], [configured]: [install] })],
    [`latest ${tool}`, say("3.0.0")],
  ]);
};
const installed = (tool, version = "2.0.0") => `${HOME_MISE}/installs/${tool}/${version}/bin/${tool}`;
const shims = `${HOME_MISE}/shims`;
/** npm, which is asked for the newest release where mise does not upgrade. */
const registry = (tool) =>
  npm(
    {
      claude: "@anthropic-ai/claude-code",
      codex: "@openai/codex",
      opencode: "opencode-ai",
      pi: "@earendil-works/pi-coding-agent",
    }[tool],
    // `opencode-ai` is 1.x; a 2 of it is not one talia offers.
    tool === "opencode" ? "1.5.0" : "3.0.0",
  );
/** A shim of `tool`: a link to mise, which dispatches on its name. */
const shimmed = (name, tool, options = {}, command = tool) => ({
  name,
  driver: tool === "claude" ? "claudeAgent" : tool,
  // The release mise holds, which talia offers to upgrade only when it is the
  // one that was read.
  ...(tool === "opencode" ? {} : { version: "2.0.0" }),
  files: {
    "home/.local/bin/mise": mise({ tool, ...options }),
    [installed(tool)]: script(),
    "tools/npm": registry(tool),
  },
  links: { [`${shims}/${command}`]: "home/.local/bin/mise" },
  path: [shims, "home/.local/bin", "tools"],
  binary: command,
});
/** The program run out of one of mise's folders, `latest` or a version's. */
const launched = (name, folder, options = {}) => ({
  name,
  driver: "claudeAgent",
  version: "2.0.0",
  files: {
    "home/.local/bin/mise": mise({ tool: "claude", ...options }),
    [installed("claude")]: script(),
    "tools/npm": registry("claude"),
  },
  links: { [`${HOME_MISE}/installs/claude/latest`]: `${HOME_MISE}/installs/claude/2.0.0` },
  path: [`${HOME_MISE}/installs/claude/${folder}/bin`, "home/.local/bin", "tools"],
});

const npmGlobal = (prefix, packageName, command) => ({
  files: { [`${prefix}/lib/node_modules/${packageName}/bin/cli.js`]: script() },
  links: { [`${prefix}/bin/${command}`]: `${prefix}/lib/node_modules/${packageName}/bin/cli.js` },
});

const volta = (name, driver, command, packageName, { held = true, shim } = {}) => ({
  name,
  driver,
  files: {
    ...(shim ? { [`home/.volta/bin/${command}`]: shim } : { "home/.volta/bin/volta-shim": script() }),
    "home/.volta/bin/volta": manager("volta", []),
    "tools/npm": npm(packageName),
    ...(held
      ? {
          [`home/.volta/tools/image/packages/${packageName}/lib/node_modules/${packageName}/package.json`]:
            '{"version":"1.0.0"}',
        }
      : {}),
  },
  links: shim ? {} : { [`home/.volta/bin/${command}`]: "home/.volta/bin/volta-shim" },
  path: ["home/.volta/bin", "tools"],
});

const current = (source, installed = true) =>
  say({ node: { source, bin_path: "ROOT/vp/node", installed } });
const vitePlus = (name, { home = "home/.vite-plus", source = "managed", installed } = {}) => ({
  name,
  driver: "codex",
  files: {
    [`${home}/bin/codex`]: script(),
    [`${home}/bin/vp`]: manager("vp", [["env current --json", current(source, installed)]]),
    "vp/npm": manager("npm", [
      ["pack --dry-run --json=false --global @openai/codex@latest", say("openai-codex-3.0.0.tgz")],
    ]),
    "tools/npm": npm("@openai/codex"),
  },
  path: [`${home}/bin`, "tools"],
});
/** A shim that hands on to the npm global behind it on `PATH`. */
const handsOn = (name, shimFolder, files) => {
  const global = npmGlobal("node", "@openai/codex", "codex");
  return {
    name,
    driver: "codex",
    files: {
      [`${shimFolder}/codex`]: script(),
      "node/bin/npm": npm("@openai/codex"),
      ...files,
      ...global.files,
    },
    links: global.links,
    path: [shimFolder, "node/bin"],
  };
};
const systemFirst = '{"shimMode":"system_first"}';

const layouts = [
  shimmed("a mise shim of claude", "claude"),
  shimmed("a mise shim of codex", "codex"),
  shimmed("a mise shim of pi", "pi"),
  { ...shimmed("a mise shim of opencode 2", "opencode"), version: "2.0.0" },
  shimmed("a mise shim of opencode 1, which mise would take to 2", "opencode"),
  shimmed("a mise shim of another name", "claude", {}, "cc"),
  shimmed("a mise tool configured by its backend", "claude", {
    configured: "npm:@anthropic-ai/claude-code",
  }),
  shimmed("a mise tool held at a version", "claude", { requested: "2" }),
  shimmed("a mise tool that is not active", "claude", { active: false }),
  launched("the latest link of a mise tool", "latest"),
  launched("one version's folder of a mise tool", "2.0.0"),
  launched("a mise install that another one shadows", "latest", { which: "ROOT/elsewhere/claude" }),
  launched("a mise install whose listing fails", "latest", { listing: false }),
  launched("a shadowed mise install whose listing fails", "latest", {
    listing: false,
    which: "ROOT/elsewhere/claude",
  }),
  {
    name: "an npm global under mise's node, with mise on the path",
    driver: "claudeAgent",
    files: {
      ...npmGlobal("node", "@anthropic-ai/claude-code", "claude").files,
      "node/bin/npm": npm("@anthropic-ai/claude-code"),
      "home/.local/bin/mise": manager("mise", [
        ["which claude", "exit 1"],
        ["ls --json --installed claude", say("[]")],
      ]),
    },
    links: npmGlobal("node", "@anthropic-ai/claude-code", "claude").links,
    path: ["node/bin", "home/.local/bin"],
  },
  {
    name: "a script that runs mise",
    driver: "claudeAgent",
    files: {
      "home/bin/claude": script("exec mise x claude -- claude\n"),
      "home/.local/bin/mise": mise({ tool: "claude" }),
      "tools/npm": npm("@anthropic-ai/claude-code"),
    },
    path: ["home/bin", "home/.local/bin", "tools"],
  },
  volta("codex from volta", "codex", "codex", "@openai/codex"),
  volta("claude from volta", "claudeAgent", "claude", "@anthropic-ai/claude-code"),
  volta("pi from volta", "pi", "pi", "@earendil-works/pi-coding-agent"),
  volta("volta's script of an older volta", "codex", "codex", "@openai/codex", {
    shim: '#!/bin/bash\nvolta run "$(basename $0)" "$@"\n',
  }),
  {
    ...volta("another script beside a package of volta", "codex", "codex", "@openai/codex", {
      shim: script("volta run codex\n"),
    }),
    noNote: true,
  },
  {
    ...volta("a shim of volta without the package", "codex", "codex", "@openai/codex", {
      held: false,
    }),
    noNote: true,
  },
  vitePlus("codex from vite+"),
  vitePlus("codex from vite+ in the xdg layout", { home: "home/.local/share/vite-plus" }),
  vitePlus("vite+ that uses the system's node", { source: "system PATH" }),
  vitePlus("vite+ whose node is not installed", { installed: false }),
  handsOn("vite+ set to system first", "home/.vite-plus/bin", {
    "home/.vite-plus/config.json": systemFirst,
  }),
  handsOn("vite+ set to system first in the xdg layout", "home/.local/share/vite-plus/bin", {
    "home/.config/vite-plus/config.json": systemFirst,
  }),
  handsOn("an omarchy account dispatcher", "home/.local/state/omarchy/agent-accounts/bin", {}),
];

const relative = (value, root) =>
  JSON.parse(JSON.stringify(value).replaceAll(root, "ROOT").replaceAll(root.toLowerCase(), "ROOT"));
const answer = HttpClient.make((request) =>
  Effect.succeed(HttpClientResponse.fromWeb(request, new Response("no network", { status: 500 }))),
);

for (const layout of layouts) {
  const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "managed-")));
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
  };
  // The scripts are run with what upstream merges into `env`: nothing of the
  // machine's own that could name another manager.
  for (const name of Object.keys(process.env)) {
    if (/^(MISE|VOLTA|VP|XDG)_/.test(name)) delete process.env[name];
  }
  Object.assign(process.env, env);
  const resolver = () =>
    ({
      codex,
      pi: Pi.PiMaintenanceResolver,
      opencode: OpenCode.openCodeUpdateFor(layout.version === "2.0.0" ? "v2" : "v1"),
    })[layout.driver];
  const options = {
    binaryPath: layout.binary ?? (layout.driver === "claudeAgent" ? "claude" : layout.driver),
    env,
  };
  const resolve =
    layout.driver === "claudeAgent"
      ? Effect.flatMap(Claude.makeClaudeMaintenanceResolution(options), (resolution) => resolution())
      : Resolver.resolveProviderMaintenanceCapabilitiesEffect(resolver(), options);
  const found = await Effect.runPromise(
    Effect.gen(function* () {
      const capabilities = yield* resolve;
      const latest = yield* Resolver.resolveLatestProviderVersion(capabilities).pipe(
        Effect.provideService(LatestVersions.ProviderLatestVersions, yield* LatestVersions.make()),
      );
      return { capabilities, latest };
    }).pipe(
      Effect.scoped,
      Effect.provide(NodeServices.layer),
      Effect.provideService(HttpClient.HttpClient, answer),
    ),
  );
  const { capabilities, latest } = found;
  const update = capabilities.update;
  const advisory = Resolver.createProviderVersionAdvisory({
    driver: layout.driver,
    currentVersion: layout.version ?? "1.0.0",
    latestVersion: latest,
    checkedAt: "1970-01-01T00:00:00.000Z",
    maintenanceCapabilities: capabilities,
  });
  const asked = NodeFS.existsSync(NodePath.join(root, "asked"))
    ? NodeFS.readFileSync(NodePath.join(root, "asked"), "utf8").trimEnd().split("\n")
    : [];
  layout.upstream = relative(
    {
      update: update && {
        command: update.command,
        executable: update.executable,
        args: update.args,
        lockKey: update.lockKey,
        // What the command is run with beside the instance's environment.
        added: Object.entries(update.env ?? {}).filter(([name, value]) => env[name] !== value),
      },
      advisory,
      asked,
    },
    root,
  );
  NodeFS.rmSync(root, { recursive: true, force: true });
}
NodeFS.writeFileSync(NodePath.join(here, "managers.json"), `${JSON.stringify(layouts, null, 1)}\n`);

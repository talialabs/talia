// Writes expected/tools.json: what the redesigned web app's own code makes of the MCP servers of
// Settings, Tools: what stops a save and what is saved, the name a server taken from an agent gets,
// the list's groups and notes, and the rows of the servers found in the agents. Made-up servers.
// Needs `. scripts/upstream-env.sh`, then `node tools.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });

const dir = mkdtempSync(join(tmpdir(), "tools-"));
let out;
try {
  const tar = join(dir, "source.tar");
  git("archive", "-o", tar, WEB, "packages/shared/src", "packages/contracts/src",
    "packages/client-runtime/src/toolsSettings.ts",
    "apps/web/src/components/settings/mcpServerForm.logic.ts", "apps/web/src/browser/webUrl.ts");
  execFileSync("tar", ["-xf", tar, "-C", dir]);
  for (const name of ["shared", "contracts", "client-runtime"]) {
    symlinkSync(join(upstream, `packages/${name}/node_modules`), join(dir, `packages/${name}/node_modules`));
    writeFileSync(join(dir, `packages/${name}/package.json`), '{"type":"module"}');
  }
  const local = (file) => {
    const path = join(dir, file);
    const to = (target) => relative(dirname(path), join(dir, target)).replace(/^(?!\.)/, "./");
    return readFileSync(path, "utf8")
      .replace(/"@t3tools\/contracts\/settings"/g, () => `"${to("packages/contracts/src/settings.ts")}"`)
      .replace(/"@t3tools\/contracts"/g, () => `"${to("packages/contracts/src/index.ts")}"`)
      .replace(/"@t3tools\/shared\/([\w./-]+)"/g, (_, name) => `"${to(`packages/shared/src/${name}.ts`)}"`);
  };
  const localise = (folder) => {
    for (const entry of readdirSync(join(dir, folder), { withFileTypes: true })) {
      const file = join(folder, entry.name);
      if (entry.isDirectory()) localise(file);
      else if (file.endsWith(".ts")) writeFileSync(join(dir, file), local(file));
    }
  };
  localise("packages/shared/src");
  localise("packages/contracts/src");

  // The web app's words for translation, as the English they are.
  const words = join(dir, "packages/shared/src/words.ts");
  writeFileSync(words, "export const msg = (first: any): any => Array.isArray(first) ? first.join('') : " +
    "typeof first === 'string' ? first : (strings: TemplateStringsArray) => strings.join('');\n" +
    "export type Msg = unknown;\n");
  const logic = join(dir, "packages/shared/src/toolsSettings.ts");
  writeFileSync(
    logic,
    readFileSync(join(dir, "packages/client-runtime/src/toolsSettings.ts"), "utf8")
      .replace(/from "gt-i18n"/, 'from "./words.ts"')
      .replace(/import \{ msg, type Msg \}/, "import { msg }")
      .replace(/from "@t3tools\/contracts"/g, 'from "../../contracts/src/index.ts"')
      .replace(/from "@t3tools\/shared\/path"/g, 'from "./path.ts"'),
  );
  const formFile = join(dir, "packages/shared/src/form.ts");
  writeFileSync(
    formFile,
    readFileSync(join(dir, "apps/web/src/components/settings/mcpServerForm.logic.ts"), "utf8")
      .replace(/from "@t3tools\/contracts"/g, 'from "../../contracts/src/index.ts"')
      .replace(/from "\.\.\/\.\.\/browser\/webUrl"/, 'from "./webUrl.ts"')
      .replace(/import \* as Schema from "effect\/Schema";/, 'import * as Schema from "effect/Schema";'),
  );
  writeFileSync(join(dir, "packages/shared/src/webUrl.ts"),
    readFileSync(join(dir, "apps/web/src/browser/webUrl.ts"), "utf8"));

  const contracts = await import(join(dir, "packages/contracts/src/index.ts"));
  const settings = await import(logic);
  const form = await import(formFile);
  const shared = await import(join(dir, "packages/shared/src/agentTools.ts"));

  // ---- the dialog ----
  const oauth = { manual: false, clientId: "", clientSecret: "", secretSaved: false, issuer: "", tokenEndpoint: "" };
  const stdio = (more) => ({
    name: "files", kind: "stdio", command: "npx", args: "", url: "", variables: [], oauth, ...more,
  });
  const http = (more) => ({ ...stdio({ name: "tracker", kind: "http", command: "" }), url: "https://mcp.example.com/mcp", ...more });
  const variable = (name, value, sensitive, savedAs) => ({
    name, value, sensitive, ...(savedAs === undefined ? {} : { savedAs }),
  });
  const manual = (more) => ({ ...oauth, manual: true, clientId: "client-1", ...more });
  const DRAFTS = [
    stdio({}),
    stdio({ name: "" }),
    stdio({ name: "  files  " }),
    stdio({ name: "Files" }),
    stdio({ name: "1files" }),
    stdio({ name: "a".repeat(48) }),
    stdio({ name: "a".repeat(49) }),
    stdio({ name: "a_b-9" }),
    stdio({ name: "t3-code" }),
    stdio({ name: "t3-code-direct" }),
    stdio({ name: "taken" }),
    stdio({ command: "   " }),
    stdio({ command: " npx ", args: "-y\n\n  \n@acme/files\n/srv/a folder" }),
    stdio({ args: "a\nb", savedArgs: ["a", "b"] }),
    stdio({ args: "a b\nc", savedArgs: ["a b\nc"] }),
    stdio({ args: "changed", savedArgs: ["a", ""] }),
    stdio({ variables: [variable("API_KEY", "value-1", true)] }),
    stdio({ variables: [variable("API_KEY", "", true)] }),
    stdio({ variables: [variable("PLAIN", "", false)] }),
    stdio({ variables: [variable("API_KEY", "", true, "API_KEY")] }),
    stdio({ variables: [variable(" RENAMED ", "", true, "API_KEY")] }),
    stdio({ variables: [variable("API_KEY", "new-value", true, "API_KEY")] }),
    stdio({ variables: [variable("", "v", true)] }),
    stdio({ variables: [variable("A B", "v", true)] }),
    stdio({ variables: [variable("A=B", "v", true)] }),
    stdio({ variables: [variable("A:B", "v", true)] }),
    stdio({ variables: [variable("A", "1", false), variable("A", "2", false)] }),
    stdio({ variables: [variable("A", "1", false), variable("a", "2", false)] }),
    http({}),
    http({ url: "" }),
    http({ url: "ftp://example.com" }),
    http({ url: "example.com/mcp" }),
    http({ url: "${BASE_URL}/mcp" }),
    http({ url: "https://${HOST}:${PORT}/mcp" }),
    http({ url: "https://mcp.${SHARD}/mcp" }),
    http({ url: "${BASE_URL:-https://example.com}" }),
    http({ url: "http://127.0.0.1:${PORT:-80}/mcp" }),
    http({ url: "https://example.com:abc/" }),
    http({ variables: [variable("Authorization", "v", true), variable("authorization", "w", true)] }),
    http({ variables: [variable("Authorization", "Bearer ${TOKEN}", false)] }),
    http({ oauth: manual({ clientId: "  " }) }),
    http({ oauth: manual({}) }),
    http({ oauth: manual({ clientSecret: "secret-1", issuer: " https://auth.example.com ", tokenEndpoint: "https://auth.example.com/token" }) }),
    http({ oauth: manual({ secretSaved: true }) }),
    http({ oauth: manual({ issuer: "auth.example.com" }) }),
    http({ oauth: manual({ tokenEndpoint: "nope" }) }),
    http({ oauth: { ...oauth, clientId: "kept-but-automatic" } }),
  ];
  const taken = new Set(["taken"]);
  const drafts = DRAFTS.map((draft, at) => {
    const numbered = { ...draft, variables: draft.variables.map((one, id) => ({ id, ...one })) };
    const problem = form.draftProblem(numbered, taken);
    return {
      draft,
      problem: problem ?? null,
      config: problem === undefined ? form.configOf(numbered, { enabled: at % 2 === 0 }) : null,
      enabled: at % 2 === 0,
    };
  });

  // What the dialog holds for a saved server.
  const TRANSPORTS = [
    { type: "stdio", command: "npx", args: ["-y", "a b"], env: [
      { name: "KEY", value: "", sensitive: true, valueRedacted: true },
      { name: "DIR", value: "/srv", sensitive: false },
    ] },
    { type: "http", url: "https://mcp.example.com", headers: [{ name: "X", value: "1", sensitive: false }] },
    { type: "http", url: "https://mcp.example.com", headers: [], oauth: { clientId: "c", issuer: "https://a.example.com", clientSecret: { value: "", sensitive: true, valueRedacted: true } } },
    { type: "http", url: "https://mcp.example.com", headers: [], oauth: { clientId: "c" } },
  ];
  const opened = TRANSPORTS.map((transport) => {
    const draft = form.draftOf("saved", transport);
    return { transport, draft: { ...draft, variables: draft.variables.map(({ id, ...one }) => one) } };
  });

  // ---- names ----
  const NAMES = ["files", "My Server!", "  9 lives  ", "___", "ÄÖ tools", "t3-code", "t3-code-direct",
    "a".repeat(60), "x--", "Server", "files"];
  const namesTaken = new Set(["files", "files-2", "server", "a".repeat(48)]);
  const names = NAMES.map((name) => ({ name, taken: [...namesTaken], suggested: contracts.suggestMcpServerName(name, namesTaken) }));

  // ---- the agents' servers ----
  const cfg = (command, args, env = []) => ({ enabled: true, transport: { type: "stdio", command, args, env } });
  const web = (url, headers = []) => ({ enabled: true, transport: { type: "http", url, headers } });
  const plain = (name, value) => ({ name, value, sensitive: false });
  const secret = (name) => ({ name, value: "", sensitive: true });
  const configs = {
    files: cfg("npx", ["-y", "files"], [plain("DIR", "/srv"), secret("KEY")]),
    "tracker-2": web("https://mcp.example.com", [secret("Authorization")]),
    joined: cfg("run", ["a b"]),
    "my-server": cfg("serve", []),
  };
  const source = (agent, driver, file, project, disabled) => ({
    agent, driver, file, ...(project ? { project } : {}), ...(disabled ? { disabled: true } : {}),
  });
  const claude = source("Claude", "claudeAgent", "~/.claude.json");
  const FOUND = [
    ["files", cfg("npx", ["-y", "files"], [plain("DIR", "/srv"), secret("KEY")]).transport],
    ["files", cfg("npx", ["-y", "files"], [plain("DIR", "/elsewhere"), secret("KEY")]).transport],
    ["files", cfg("npx", ["-y", "files"], [plain("DIR", "/srv")]).transport],
    ["other", cfg("npx", ["-y", "files"], [plain("DIR", "/srv"), secret("KEY")]).transport],
    ["tracker", web("https://mcp.example.com", [secret("authorization")]).transport],
    ["tracker", web("https://mcp.example.com/other", [secret("authorization")]).transport],
    ["joined", cfg("run", ["a", "b"]).transport],
    ["My Server", cfg("serve", []).transport],
    ["zeta", cfg("zeta", []).transport],
    ["old", undefined],
  ].map(([name, transport]) => ({
    name, ...(transport ? { transport } : { unsupported: "sse" }), valuesToEnter: [], dropped: [], sources: [claude],
  }));
  const agents = {
    configs,
    servers: FOUND,
    added: FOUND.map((server) => settings.isAgentMcpServerInT3(server, configs)),
    sorted: settings.sortAgentMcpServers(FOUND, configs).map((server) => FOUND.indexOf(server)),
  };
  const SOURCES = [
    [claude],
    [claude, claude],
    [claude, source("Codex", "codex", "~/.codex/config.toml")],
    [source("Claude", "claudeAgent", "~/.claude.json", "~/code/app/"), source("Claude", "claudeAgent", "~/.claude.json", "~/code/web"), source("Claude", "claudeAgent", "~/x.json", "~/code/app")],
  ];
  const sources = SOURCES.map((list) => ({
    sources: list, short: settings.formatAgentSourcesCompact(list), long: settings.formatAgentSourcesDetail(list),
  }));
  const OFF = [
    { disabledAgentMcpServers: ["a"], mcpServers: {}, projectSettingsOverrides: {} },
    { disabledAgentMcpServers: ["a"], mcpServers: { a: configs.files }, projectSettingsOverrides: {} },
    { disabledAgentMcpServers: ["a"], mcpServers: {}, projectSettingsOverrides: { p: { mcpServers: { a: { enabled: false } } } } },
    { disabledAgentMcpServers: ["a"], mcpServers: {}, projectSettingsOverrides: { p: { mcpServers: { a: configs.files } } } },
    { disabledAgentMcpServers: [], mcpServers: {}, projectSettingsOverrides: {} },
  ];
  const off = OFF.map((one) => ({ settings: one, off: shared.isAgentMcpServerOff(one, "a") }));

  // ---- a project's own servers, and the names talia gives agents ----
  const layered = {
    mcpServers: { a: configs.files },
    projectSettingsOverrides: {
      p: { mcpServers: { b: configs.files, c: { enabled: false } } },
      q: {},
    },
  };
  const own = {
    settings: layered,
    ours: ["a", "b", "c", "d"].map((name) => ({ name, ours: shared.isT3McpServer(layered, name) })),
    projects: ["p", "q", "r"].map((project) => ({
      project, configs: settings.projectMcpServerConfigs(layered, project),
    })),
  };

  // ---- the list ----
  const SIGN_INS = ["signed-in", "signed-out", "no-sign-in", "unreachable"];
  const REASONS = [undefined, "labs-off", "turned-off", "runs-locally", "insecure-address"];
  const list = [];
  SIGN_INS.forEach((signIn, i) =>
    REASONS.forEach((unavailable, j) => {
      list.push({
        name: `s${(i * 7 + j * 3) % 20}-${i}${j}`, summary: "x", signIn,
        ...(unavailable ? { unavailable } : {}),
        ...(signIn === "unreachable" && j === 1 ? { unreachableReason: "untrusted-certificate" } : {}),
      });
    }));
  const headed = web("https://mcp.example.com", [plain("X", "1")]);
  const notes = list.map((server) => [undefined, headed, configs.files].map((config) => {
    const note = settings.mcpServerNote(server, config);
    if (note === null) return null;
    const copy = settings.mcpServerNoteCopy(note, false);
    return { tone: note.tone, label: copy.label, detail: copy.detail };
  }));
  const grouped = (servers) => {
    const { groups, showGroupHeaders } = settings.groupMcpServers(servers);
    return {
      headings: showGroupHeaders,
      groups: groups.map((group) => ({
        heading: settings.MCP_SERVER_GROUP_LABELS[group.group],
        names: group.servers.map((server) => server.name),
      })),
    };
  };
  const SUBSETS = [list, list.filter((s) => s.signIn === "no-sign-in"), list.filter((s) => s.signIn === "signed-in"),
    list.filter((s) => s.unavailable === "labs-off"), list.filter((s) => s.signIn === "signed-out" && s.unavailable === "labs-off"),
    list.filter((s) => s.signIn === "signed-in" && s.unavailable === "labs-off"), []];
  const views = SUBSETS.map((servers) => {
    const impact = settings.gatewayOffImpact(false, servers);
    return { servers, ...grouped(servers), off: impact === null ? null : settings.GATEWAY_OFF_MESSAGES[impact] };
  });

  out = { drafts, opened, names, agents, sources, off, own, list, notes, views };
} finally {
  rmSync(dir, { recursive: true, force: true });
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/tools.json", import.meta.url), `${JSON.stringify(out, null, 1)}\n`);

// Records whose token upstream's `GitHubAgentEnvironment.forCheckout` hands an
// agent, over its own `GitHubCredentials`, with a scripted `git` and `gh`. The
// checkouts, the settings, the logins and their tokens are made up, and go into
// the expectation too: the Rust test makes the same checkouts.
import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Redacted = await pkg("effect/Redacted");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const Contracts = await file("packages/contracts/src/index.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const { applyServerSettingsPatch } = await file("packages/shared/src/serverSettings.ts");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const github = "packages/source-control-github/src/server";
const AgentEnvironment = await file(`${github}/gitHubAgentEnvironment.ts`);
const Credentials = await file(`${github}/GitHubCredentials.ts`);

const WEB = [["origin", "https://github.com/acme/web.git"]];
const owners = (table) => ({ hosts: { "github.com": { owners: table } } });
const GH = {
  "github.com": { accounts: { work: "work-token", personal: "personal-token" }, active: "personal" },
};

const CASES = [
  { name: "chosen for the owner", settings: owners({ acme: "work" }) },
  { name: "chosen for the repository over its owner",
    settings: { hosts: { "github.com": { owners: { acme: "work" }, repositories: { "acme/web": "personal" } } } } },
  { name: "chosen for the host", settings: { hosts: { "github.com": { account: "work" } } } },
  { name: "chosen for another owner", settings: owners({ other: "work" }) },
  { name: "nothing chosen", settings: {} },
  { name: "the owner and the rule differ in case", remotes: [["origin", "https://github.com/ACME/Web.git"]],
    settings: owners({ Acme: "work" }) },
  { name: "the active login is the chosen one", settings: owners({ acme: "personal" }) },
  { name: "the chosen login gh no longer holds", settings: owners({ acme: "gone" }) },
  { name: "the next choice serves when the first is gone",
    settings: { hosts: { "github.com": { owners: { acme: "gone" }, account: "work" } } } },
  { name: "gh is not signed in", settings: owners({ acme: "work" }), gh: {} },
  { name: "gh is not installed", settings: owners({ acme: "work" }), gh: null },
  { name: "a saved token outranks the choice",
    settings: { ...owners({ acme: "work" }), tokens: { "github.com": "saved-token" } } },
  { name: "GH_TOKEN of the server outranks the choice", env: { GH_TOKEN: "env-token" }, settings: owners({ acme: "work" }) },
  { name: "GITHUB_TOKEN of the server outranks the choice", env: { GITHUB_TOKEN: "env-token" },
    settings: owners({ acme: "work" }) },
  { name: "a host turned off", settings: { hosts: { "github.com": { enabled: false, owners: { acme: "work" } } } } },
  { name: "an Enterprise Server keeps its own login",
    remotes: [["origin", "https://ghe.example.test/acme/web.git"]],
    settings: { hosts: { "ghe.example.test": { owners: { acme: "work" } } } },
    gh: { "ghe.example.test": { accounts: { work: "work-token" }, active: "work" } } },
  { name: "GHE.com", remotes: [["origin", "https://acme.ghe.com/acme/web.git"]],
    settings: { hosts: { "acme.ghe.com": { owners: { acme: "work" } } } },
    gh: { "acme.ghe.com": { accounts: { work: "ghe-token" }, active: "work" } } },
  { name: "another forge", remotes: [["origin", "https://gitlab.com/acme/web.git"]], settings: owners({ acme: "work" }) },
  { name: "a host that only looks like GitHub", remotes: [["origin", "https://github.com.example.test/acme/web.git"]],
    settings: { hosts: { "github.com.example.test": { owners: { acme: "work" } }, "github.com": { owners: { acme: "work" } } } } },
  { name: "no remote", remotes: [], settings: { hosts: { "github.com": { account: "work" } } } },
  { name: "an SSH alias of github.com", remotes: [["origin", "git@github.com-work:acme/web.git"]],
    settings: owners({ acme: "work" }) },
  { name: "GH_REPO names another repository", env: { GH_REPO: "other/tool" },
    settings: owners({ acme: "work", other: "personal" }) },
  { name: "GH_REPO names a repository nothing is chosen for", env: { GH_REPO: "other/tool" },
    settings: owners({ acme: "work" }) },
  { name: "GH_REPO names an Enterprise Server", env: { GH_REPO: "ghe.example.test/acme/web" },
    settings: owners({ acme: "work" }) },
  { name: "GH_REPO is blank", env: { GH_REPO: "  " }, settings: owners({ acme: "work" }) },
  { name: "GH_HOST says where GH_REPO is", env: { GH_REPO: "acme/web", GH_HOST: "Acme.ghe.com" },
    settings: { hosts: { "acme.ghe.com": { owners: { acme: "work" } } } },
    gh: { "acme.ghe.com": { accounts: { work: "ghe-token" }, active: "work" } } },
  { name: "upstream before origin, as gh ranks them",
    remotes: [["origin", "https://github.com/me/web.git"], ["upstream", "https://github.com/acme/web.git"]],
    settings: owners({ acme: "work", me: "personal" }) },
  { name: "the marked remote", remotes: [["origin", "https://github.com/me/web.git"], ["upstream", "https://github.com/acme/web.git"]],
    marks: [["upstream", "base"]], settings: owners({ acme: "work", me: "personal" }) },
  { name: "a marked repository", remotes: [["origin", "https://github.com/me/web.git"]],
    marks: [["origin", "acme/web"]], settings: owners({ acme: "work", me: "personal" }) },
  // Settings are decoded before they are read: keys are trimmed and lowercased
  // and the last of those that collide stays, names of logins are trimmed, and
  // one that cannot be decoded drops everything saved for GitHub.
  { name: "owners that differ only in case, the last one wins",
    settings: owners({ acme: "personal", Acme: "personal", ACME: "work" }) },
  { name: "owners that differ only in case, the lowercase one not last",
    settings: owners({ Acme: "work", acme: "personal" }) },
  { name: "repositories that differ only in case",
    settings: { hosts: { "github.com": { repositories: { "acme/web": "personal", "Acme/Web": "work" } } } } },
  { name: "hosts that differ only in case",
    settings: { hosts: { "github.com": { account: "personal" }, "GitHub.com": { account: "work" } } } },
  { name: "keys and logins written with spaces",
    settings: { hosts: { " GitHub.com ": { owners: { " Acme ": " work " } } } } },
  { name: "the login of a host written with spaces", settings: { hosts: { "github.com": { account: " work " } } } },
  { name: "an empty login of the host", settings: { hosts: { "github.com": { account: "", owners: { acme: "work" } } } } },
  { name: "a blank login of an owner",
    settings: { hosts: { "github.com": { owners: { acme: "  " }, account: "work" } } } },
  { name: "an empty login for another host",
    settings: { hosts: { "github.com": { owners: { acme: "work" } }, "other.example.test": { account: "" } } } },
  { name: "an empty owner", settings: owners({ acme: "work", "": "work" }) },
  { name: "a blank host", settings: { hosts: { "  ": { account: "work" }, "github.com": { owners: { acme: "work" } } } } },
];

/** `git remote -v` and `git config --get-regexp` of the checkout. */
const listing = (remotes) =>
  [...remotes]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, url]) => `${name}\t${url} (fetch)\n${name}\t${url} (push)\n`)
    .join("");
const resolved = (marks) => marks.map(([name, value]) => `remote.${name}.gh-resolved ${value}\n`).join("");

const ran = (stdout) => Effect.succeed(TestHost.processOutput(stdout));
const failed = (input) =>
  Effect.fail(
    Contracts.VcsProcessExitError.fromProcessExit(
      { operation: input.operation, command: input.command, cwd: input.cwd, argumentCount: input.args.length },
      { exitCode: 1, stderr: "", stderrTruncated: false },
      "command-failed",
    ),
  );

function run(test) {
  return (input) => {
    const { command, args } = input;
    if (command === "git") {
      if (args[0] === "remote") return ran(listing(test.remotes));
      return test.marks.length === 0 && input.allowNonZeroExit
        ? Effect.succeed(TestHost.processOutput("", { exitCode: 1 }))
        : ran(resolved(test.marks));
    }
    if (test.gh === null) return failed(input);
    if (args[0] === "auth") {
      const host = test.gh[args[3]];
      const login = args[4] === "--user" ? args[5] : host?.active;
      const token = host?.accounts[login];
      return token === undefined ? failed(input) : ran(`${token}\n`);
    }
    const active = test.gh[args[4]]?.active;
    return active === undefined ? failed(input) : ran(`${active}\n`);
  };
}

const recorded = [];
for (const given of CASES) {
  const test = { remotes: WEB, marks: [], env: {}, gh: GH, ...given };
  const settings = applyServerSettingsPatch(Contracts.DEFAULT_SERVER_SETTINGS, {
    sourceControlHosts: {
      github: {
        ...test.settings,
        hosts: Object.fromEntries(
          Object.entries(test.settings.hosts ?? {}).map(([host, choice]) => [host, { enabled: true, ...choice }]),
        ),
      },
    },
  });
  const host = TestHost.layer({ settings, process: { run: run(test) } });
  const token = await Effect.runPromise(
    Effect.gen(function* () {
      const forCheckout = yield* AgentEnvironment.make;
      const environment = yield* forCheckout("/repo");
      return environment.GH_TOKEN === undefined ? null : Redacted.value(environment.GH_TOKEN);
    }).pipe(
      Effect.provide(Layer.effect(Credentials.GitHubCredentials, Credentials.make)),
      Effect.provide(Layer.mergeAll(host, NodeServices.layer, NodeCrypto.layer)),
      Effect.provideService(HostProcess.Environment, { DBUS_SESSION_BUS_ADDRESS: "unix:path=/nowhere", ...test.env }),
    ),
  );
  recorded.push({ ...test, token });
}
writeExpected("agent_env", recorded);
for (const test of recorded) console.log(`${test.token ?? "-"}\t${test.name}`);

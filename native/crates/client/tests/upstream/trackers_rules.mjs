// Writes expected/trackers_rules.json: what the redesigned web app says of GitHub's account rules
// (`SourceControlAccountSettings.logic.ts`) and of projects bound to an issue tracker's scopes
// (`state/issueTrackers.ts`), from its own code, for made-up hosts, logins and bindings. Needs
// `. scripts/upstream-env.sh`, then `node trackers_rules.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

/** The source of one top-level function. */
const only = (source, name) =>
  source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0];

const dir = mkdtempSync(join(tmpdir(), "trackers-rules-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  const core = read("packages/source-control-core/src/shared/definition.ts");
  put(
    "clients.ts",
    `${only(core, "hostAccountsFor")}
${only(core, "projectChangeRequestHost")}
export const sourceControlClients = { changeRequestHost: projectChangeRequestHost };
`,
  );
  put(
    "rules.ts",
    read("apps/web/src/components/settings/SourceControlAccountSettings.logic.ts").replaceAll(
      '"@t3tools/client-runtime/source-control-clients"',
      '"./clients.ts"',
    ),
  );
  const trackers = read("packages/client-runtime/src/state/issueTrackers.ts");
  const scopes = read("packages/contracts/src/issue.ts").match(
    /^export const issueTrackerBindingScopes = [\s\S]*?\n];\n/m,
  )[0];
  put(
    "bindings.ts",
    `const MAX_ISSUE_TRACKER_ADDITIONAL_SCOPES = 250;
${scopes}
${[
  "issueTrackerBindings",
  "issueTrackerBindingIsFor",
  "boundIssueTrackerScopes",
  "issueTrackerBindingFor",
  "issueTrackerBindInput",
  "issueTrackerScopeOptions",
]
  .map((name) => only(trackers, name))
  .join("\n")}
export { issueTrackerBindingIsFor };
`,
  );
  const rules = await import(join(dir, "rules.ts"));
  const bind = await import(join(dir, "bindings.ts"));

  const login = (host, account, more = {}) => ({ host, account, active: false, authenticated: true, ...more });
  const FOUND = [
    [],
    [login("github.com", "mira", { active: true })],
    [login("github.com", "mira"), login("github.com", "juno", { active: true }), login("ghe.example", "kit")],
    [
      login("github.com", "old", { active: true, authenticated: false, error: "expired" }),
      login("github.com", "bare", { authenticated: false }),
      login("github.com", "mira"),
      login("github.com", "ci", { environmentVariable: "GH_TOKEN", active: true }),
    ],
    [login("ghe.example", "ci", { environmentVariable: "GH_ENTERPRISE_TOKEN" })],
  ];
  const HOSTS = [
    {},
    { "github.com": { enabled: false } },
    { "github.com": { enabled: true, account: "juno" } },
    { "github.com": { enabled: true, account: "gone", owners: { harbour: "juno" } } },
    {
      "github.com": { enabled: true, owners: { harbour: "mira" }, repositories: { "harbour/quay": "juno" } },
      "other.example": { enabled: true, repositories: { "a/b": "x" } },
      "empty.example": { enabled: false, owners: {} },
    },
  ];
  const CHANGES = [
    { enabled: false },
    { enabled: true },
    { account: "juno" },
    { account: null },
    { rule: ["owners", " Harbour ", "juno"] },
    { rule: ["owners", "harbour", null] },
    { rule: ["repositories", "harbour/quay", "mira"] },
    { rule: ["repositories", "harbour/quay", null] },
  ];
  const identity = (provider, owner, name, key) => ({ provider, owner, name, canonicalKey: key });
  const IDENTITIES = [
    identity("github", "Harbour", "Quay", "github.com/harbour/quay"),
    identity("github", "harbour", "slip", "GitHub.com/harbour/slip"),
    identity("github", "acme", "tool", "ghe.example/acme/tool"),
    identity("gitlab", "harbour", "quay", "gitlab.com/harbour/quay"),
    identity("github", " ", "x", "github.com/x"),
    identity("github", "bare", "repo", ""),
  ];
  const REPOSITORIES = ["", "harbour/quay", "Harbour/Quay ", "harbour/slip", "harbour", "acme/tool"];

  const account = FOUND.map((found) => {
    const groups = rules.groupHostAccounts(found);
    return {
      found,
      groups,
      hosts: HOSTS.map((hosts) => ({
        hosts,
        listed: rules.withSavedRuleHosts(groups, hosts).map((group) => group.host),
        each: rules.withSavedRuleHosts(groups, hosts).map((group) => {
          const choice = hosts[group.host];
          return {
            effective: REPOSITORIES.map((repository) => rules.effectiveHostAccount(group, choice, repository)),
            starting: REPOSITORIES.map((name) => [
              rules.newOverrideAccount(group, choice, "owner", name),
              rules.newOverrideAccount(group, choice, "repository", name),
            ]),
            candidates: rules.accountRuleCandidates("github", group.host, IDENTITIES, choice),
            overrides: rules.accountOverrides(choice),
          };
        }),
        changed: CHANGES.map((change) => {
          const next = change.rule
            ? { [change.rule[0]]: rules.nextAccountRules(hosts["github.com"]?.[change.rule[0]], change.rule[1], change.rule[2]) }
            : change;
          return rules.nextHostAccountChoices(hosts, "github.com", next);
        }),
      })),
    };
  });

  const binding = (tracker, scope, accountId, additionalScopes) => ({
    tracker,
    scope,
    ...(accountId ? { accountId } : {}),
    ...(additionalScopes ? { additionalScopes } : {}),
  });
  const BINDINGS = [
    null,
    binding("linear", "ENG"),
    binding("linear", "ENG", null, ["OPS", "DES"]),
    binding("linear", "ENG", "a2"),
    binding("jira", "HAR", null, ["ENG"]),
  ];
  const ACCOUNTS = [
    { tracker: "linear" },
    { tracker: "linear", accountId: "a2" },
    { tracker: "jira" },
  ];
  const PICKS = [[], ["ENG"], ["OPS", "ENG"], ["DES", "OPS"], ["NEW", "ENG", "DES"]];
  const OFFERED = [
    { key: "ENG", name: "Engineering" },
    { key: "OPS", name: "Operations" },
  ];
  const binds = ACCOUNTS.map((tracker) => ({
    tracker,
    bindings: BINDINGS.map((current) => {
      const bound = bind.boundIssueTrackerScopes(tracker, current ?? undefined);
      return {
        current,
        bound,
        options: bind.issueTrackerScopeOptions({ ...tracker, scopes: OFFERED }, bound),
        picked: PICKS.map((picked) => {
          const next = bind.issueTrackerBindingFor(tracker, bound, picked);
          return { picked, input: bind.issueTrackerBindInput("p1", tracker, next) };
        }),
      };
    }),
  }));
  const merged = bind.issueTrackerBindings({
    bindings: { p1: BINDINGS[1] },
    accountBindings: { p2: BINDINGS[3] },
  });

  const definition = read("packages/source-control-core/src/shared/definition.ts");
  const base = read("packages/contracts/src/baseSchemas.ts");
  const constant = (source, name) =>
    source.match(new RegExp(`^(export )?const ${name}\\b[\\s\\S]*?;\\n`, "m"))[0];
  const effect = `${process.env.TALIA_UPSTREAM}/packages/source-control-core/node_modules/effect/dist`;
  const trimming = base.slice(base.indexOf("export const TrimmedString"), base.indexOf("// Keeps edge whitespace"));
  const helpers = base.slice(0, base.indexOf("export const TrimmedString")).replace(/^import .*\n/gm, "");
  put(
    "schema.ts",
    `import * as Effect from "${effect}/Effect.js";
import * as Schema from "${effect}/Schema.js";
import * as SchemaTransformation from "${effect}/SchemaTransformation.js";
${helpers}
${trimming}
${constant(definition, "SourceControlHostName")}
${constant(definition, "AccountRuleKey")}
${constant(definition, "HostAccountChoice")}
export const Hosts = Schema.Record(SourceControlHostName, HostAccountChoice);
export const decode = (saved) => Schema.decodeUnknownOption(Hosts)(saved);
`,
  );
  const schema = await import(join(dir, "schema.ts"));
  const SAVED = [
    { "GitHub.com": { account: " work ", owners: { Acme: "juno" }, repositories: { " Harbour/Quay ": "mira" } } },
    { " github.com ": { enabled: false, extra: 1 } },
    { "github.com": { account: "first" }, "GitHub.com": { account: "last" } },
    { "github.com": { owners: { Acme: "first", " acme": "last" } } },
    { "github.com": { account: "" } },
    { "github.com": { account: "mira" }, "other.example": { owners: { " ": "x" } } },
    { "github.com": { enabled: "no" } },
    {},
  ];
  const decoded = SAVED.map((saved) => {
    const read = schema.decode(saved);
    return { saved, read: read._tag === "Some" ? read.value : {} };
  });

  const out = new URL("./expected/trackers_rules.json", import.meta.url);
  mkdirSync(new URL("./expected/", import.meta.url), { recursive: true });
  writeFileSync(
    out,
    `${JSON.stringify({ account, identities: IDENTITIES, repositories: REPOSITORIES, changes: CHANGES, offered: OFFERED, binds, merged, decoded })}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}

// Writes tests/fixtures/rules.json: what upstream's own code gives a subagent's
// session, for the parent's rules and the session's rules of each case.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { openCodePermissionRules: rulesOf, openCodeChildPermissionRules: childRules } = await load(
  "packages/provider-opencode/src/server/adapter.ts",
);

const policy = (runtimeMode, approvalPolicy, type) => ({
  runtimeMode,
  approvalPolicy,
  sandboxPolicy: { type },
  cwd: "/work",
});
const full = rulesOf(policy("full-access", "never", "dangerFullAccess"));
const asking = rulesOf(policy("approval-required", "on-request", "readOnly"), ["grill-me"]);
const rule = (permission, action, pattern = "*") => ({ permission, pattern, action });
const task = rule("task", "deny");
const denies = asking.filter((it) => it.action === "deny");

const cases = [];
for (const parent of [full, asking]) {
  for (const child of [
    [],
    [task],
    // As OpenCode makes one: the parent's denies, and its own.
    [...denies, task],
    // As talia wrote one before, with a rule of its own that would widen.
    [...childRules(asking, [task]), rule("bash", "allow")],
    [...childRules(full, [task, rule("edit", "deny", "*.lock")])],
  ]) {
    for (const previous of [[], denies]) {
      cases.push({ parent, child, previous, rules: childRules(parent, child, previous) });
    }
  }
}
fs.writeFileSync(`${crate}tests/fixtures/rules.json`, `${JSON.stringify(cases)}\n`);
process.exit(0);

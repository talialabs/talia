// Writes upstream's GraphQL documents into src/github/queries/, as upstream's
// client sends them: an aliased one (a resolver that batches) in the form it
// takes for a single request. Run it again for a new pin.

import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { file, here } from "./lib.mjs";

const github = "packages/source-control-github/src/server";

/** `[file name, module, export, aliased]` */
const QUERIES = [
  ["summary", "pullRequestBatches", "PullRequestSummary", true],
  ["summary_with_stacks", "pullRequestBatches", "PullRequestSummaryWithStacks", true],
  ["pull_requests_by_head", "sourceControlProvider", "PullRequestsByHead", true],
];

export const render = (operation, aliased) => {
  const { kind = "query", name, template } = operation;
  const prefix = aliased ? "_0_" : "";
  const body = (parts) =>
    typeof parts === "string" ? parts : parts.map((part, i) => (i % 2 ? prefix + part : part)).join("");
  const variables = template.variables.map((v) => `$${prefix}${v.name}:${v.body}`).join("");
  const fields = template.selections
    .map((s) => `${aliased ? `${prefix}${s.name}:` : ""}${s.name}${body(s.body)}`)
    .join(" ");
  const fragments = (template.fragments ?? [])
    .map((f) => `fragment ${f.name} ${f.body.join("")}`)
    .join("");
  const cost = kind === "query" ? "rateLimit{cost} " : "";
  const head = variables === "" ? name : `${name}(${variables})`;
  return `${kind} ${head}{${cost}${fields}}${fragments}`;
};

const directory = NodePath.join(here, "../../src/github/queries");
NodeFS.mkdirSync(directory, { recursive: true });
const modules = new Map();
for (const [target, module, name, aliased] of QUERIES) {
  if (!modules.has(module)) modules.set(module, await file(`${github}/${module}.graphql.ts`));
  const operation = modules.get(module)[name];
  if (operation === undefined) throw new Error(`no operation ${name} in ${module}`);
  NodeFS.writeFileSync(NodePath.join(directory, `${target}.graphql`), render(operation, aliased));
}

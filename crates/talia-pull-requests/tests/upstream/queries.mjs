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

/** `[file name, module, export]` of the documents no resolver batches. */
const PLAIN = [
  ["thread_comments", "pullRequestReviews", "ReviewThreadComments"],
  ["repository_labels", "pullRequestReads", "RepositoryLabels"],
  ["repository_authors", "pullRequestReads", "RepositoryAuthors"],
  ["repository_references", "pullRequestReads", "RepositoryReferences"],
  ["preview", "pullRequestReads", "PullRequestPreview"],
  ["file_stats", "pullRequestReads", "PullRequestFileStats"],
  ["routing_viewer", "pullRequestReads", "RoutingIdentityViewer"],
  ["check_contexts", "pullRequestReads", "PullRequestCheckContexts"],
  ["base_merge_rules", "pullRequestReads", "PullRequestBaseMergeRules"],
];

/** A document as the client sends it: it adds the cost to every query. */
const sent = ({ document }) =>
  document.replace(/^query \w+(?:\([^{}]*\))?\{/, "$&rateLimit{cost} ");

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
const operation = async (module, name) => {
  if (!modules.has(module)) modules.set(module, await file(`${github}/${module}.graphql.ts`));
  const found = modules.get(module)[name];
  if (found === undefined) throw new Error(`no operation ${name} in ${module}`);
  return found;
};
const write = (target, document) =>
  NodeFS.writeFileSync(NodePath.join(directory, `${target}.graphql`), document);
for (const [target, module, name, aliased] of QUERIES) {
  write(target, render(await operation(module, name), aliased));
}
for (const [target, module, name] of PLAIN) {
  write(target, sent(await operation(module, name)));
}

/** The files that hold several documents, one a line: only these are rewritten. */
const LINES = [
  ["activity", "pullRequestReviews", ["ReviewThreads", "ReviewThreadPages"]],
  ["actions", "pullRequestReads", ["ReviewerCandidates"]],
];
for (const [target, module, names] of LINES) {
  const path = NodePath.join(directory, `${target}.graphql`);
  const lines = NodeFS.readFileSync(path, "utf8").split("\n");
  for (const name of names) {
    const at = lines.findIndex((line) => line.startsWith(`query ${name}(`));
    if (at === -1) throw new Error(`no line for ${name} in ${target}.graphql`);
    lines[at] = sent(await operation(module, name));
  }
  NodeFS.writeFileSync(path, lines.join("\n"));
}

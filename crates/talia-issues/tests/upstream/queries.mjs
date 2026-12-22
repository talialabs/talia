// Writes upstream's GraphQL documents into src/queries/, as upstream's client
// sends them (it adds the cost to every query). Run it again for a new pin.

import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { file, here } from "./lib.mjs";

const github = "packages/source-control-github/src/server";
const issues = await file(`${github}/issues.graphql.ts`);
const mutations = await file(`${github}/pullRequestMutations.graphql.ts`);

const directory = NodePath.join(here, "../../src/queries");
NodeFS.mkdirSync(directory, { recursive: true });
const sent = ({ document }) => document.replace(/^query \w+(?:\([^{}]*\))?\{/, "$&rateLimit{cost} ");
const names = [
  ...["Search", "SearchWithStatus", "Detail", "DetailWithStatus", "Comments", "LinkMetadata", "NodeId"],
  ...["CommentScope", "Candidates", "Templates", "Viewer", "Collections", "Statuses"],
].map((name) => `Issue${name}`);
for (const [module, name] of [
  ...names.map((name) => [issues, name]),
  [issues, "SetIssueStatus"],
  [mutations, "AddReaction"],
  [mutations, "RemoveReaction"],
]) {
  const operation = module[name];
  if (operation === undefined) throw new Error(`no operation ${name}`);
  const snake = name.replace(/(?<=[a-z])(?=[A-Z])/g, "_").toLowerCase();
  NodeFS.writeFileSync(NodePath.join(directory, `${snake}.graphql`), sent(operation));
}

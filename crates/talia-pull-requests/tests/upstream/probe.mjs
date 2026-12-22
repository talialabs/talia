import { file } from "./lib.mjs";
const q = await file("packages/source-control-github/src/server/sourceControlProvider.graphql.ts");
console.log(Object.keys(q.PullRequestsByHead), JSON.stringify(q.PullRequestsByHead.template));

// What `pullRequests.*` asks `glab` and answers for a project on GitLab
// (`PullRequestService` over the GitLab provider). Projects and answers are
// invented.

import { writeExpected } from "./lib.mjs";
import { serve } from "./gitlab_fake.mjs";

const reference = { provider: "gitlab", host: "gitlab.com", projectId: "app", repository: "acme/group/app", number: 4 };
const CASES = [
  { name: "the open ones", method: "list", input: { state: "open" } },
  { name: "one merge request", method: "detail", input: reference },
  { name: "its conversation", method: "activity", input: reference },
  { name: "its changes", method: "diff", input: reference },
  ...[4, 5, 6].map((number) => ({ name: `the summary of ${number}`, method: "summary", input: { ...reference, number }, options: { bypassCache: true } })),
];

const upstream = serve();
const recorded = [];
for (const test of CASES) {
  const said = await upstream.call((pullRequests) => pullRequests[test.method](test.input, test.options));
  recorded.push({ ...test, answer: said, asked: upstream.taken() });
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 300) : "ok");
}
await upstream.dispose();
writeExpected("gitlab", recorded);

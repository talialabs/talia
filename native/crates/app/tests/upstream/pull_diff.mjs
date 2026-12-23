// What the invented GitHub of `tests/it/pull_diff.rs` answers about pull request 7, by the name of
// the request: the answers the server's own tests recorded. `node pull_diff.mjs > pull_diff.json`
// makes the file again.
import { readFileSync } from "node:fs";

const recorded = (file, name) => {
  const at = `../../../../../crates/talia-pull-requests/tests/upstream/expected/${file}.json`;
  const cases = JSON.parse(readFileSync(new URL(at, import.meta.url), "utf8"));
  return cases.find((one) => one.name === name).exchanges;
};
const answers = {};
const take = (exchanges) => {
  for (const { request, reply } of exchanges) {
    const name = request.body?.operationName ?? `${request.method} ${request.path}`;
    if (reply.status === undefined) answers[name] ??= reply.body;
  }
};
take(recorded("detail", "an open one with checks, reviewers and labels"));
take(recorded("activity", "a conversation"));
take(recorded("viewed", "two pages of files").slice(1));
take(recorded("diff", "one commit").slice(2));
const [whole] = recorded("diff", "the whole diff");
answers["DIFF /repos/Acme/App/pulls/7"] = whole.reply.body;
process.stdout.write(`${JSON.stringify(answers, null, 1)}\n`);

// What the invented GitHub of `tests/it/pulls.rs` answers, by the name of the request: the answers
// the server's own list tests recorded. `node pulls.mjs > pulls.json` makes the file again.
import { readFileSync } from "node:fs";

const recorded = "../../../../../crates/talia-pull-requests/tests/upstream/expected/list.json";
const [every] = JSON.parse(readFileSync(new URL(recorded, import.meta.url), "utf8"));

const reply = (name) =>
  every.exchanges.find(
    ({ request }) => (request.body?.operationName ?? `${request.method} ${request.path}`) === name,
  ).reply.body;

const names = ["GET /user", "PullRequestSearchWithStacks"];
process.stdout.write(`${JSON.stringify(Object.fromEntries(names.map((name) => [name, reply(name)])), null, 1)}\n`);

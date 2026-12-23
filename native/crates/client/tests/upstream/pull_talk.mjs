// Writes expected/pull_talk.json: how the web app puts a pull request's conversation together.
// The server says each thread's comments in `comments` too.
// Needs `. scripts/upstream-env.sh`, then `node pull_talk.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });
const between = (source, from) => {
  const start = source.indexOf(from);
  if (start < 0) throw new Error(`no ${from}`);
  return source.slice(start, source.indexOf("\n}", start) + 2).replace(/^export /, "") + "\n";
};

const detail = read("apps/web/src/components/pullRequest/pullRequestDetail.logic.ts");
const logic = [
  between(detail, "function instant("),
  between(detail, "export function pullRequestConversationItems("),
  "export { pullRequestConversationItems };",
].join("");
const folder = mkdtempSync(join(tmpdir(), "pull-talk-"));
writeFileSync(join(folder, "logic.ts"), logic);
const web = await import(join(folder, "logic.ts"));
rmSync(folder, { recursive: true });

const at = (hour) => `2026-03-04T${String(hour).padStart(2, "0")}:00:00.000Z`;
const loose = (id, hour) => ({ id, kind: "issue-comment", author: { login: "ada" }, body: id, createdAt: at(hour), url: null });
const inThread = (id, hour) => ({ id, author: { login: "bea" }, body: id, createdAt: at(hour), url: null });
const flat = (id, hour) => ({ ...inThread(id, hour), kind: "review-comment", path: "a.rs", reviewState: null });
const thread = (id, comments) => ({ id, path: "a.rs", line: 3, isResolved: false, comments });

const cases = [
  { comments: [loose("c1", 1), flat("n1", 2), loose("c2", 3), flat("n2", 4)], reviewThreads: [thread("t1", [inThread("n1", 2), inThread("n2", 4)])] },
  // Listed out of order, and a thread the flat list says nothing of.
  { comments: [loose("c1", 5), flat("n2", 8), flat("n1", 6)], reviewThreads: [thread("t2", [inThread("n2", 8), inThread("n1", 6)]), thread("t1", [inThread("m1", 2)])] },
  { comments: [loose("c1", 1)], reviewThreads: [thread("t1", [])] },
  { comments: [loose("c2", 7), loose("c1", 2)], reviewThreads: [thread("t1", [inThread("n1", 4)])] },
].map((given) => ({
  activity: given,
  items: web.pullRequestConversationItems(given.comments, given.reviewThreads).map((item) =>
    item.kind === "comment" ? item.id : { thread: item.id, comments: [item.root, ...item.replies].map((one) => one.id) },
  ),
}));

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/pull_talk.json", import.meta.url), JSON.stringify(cases) + "\n");
console.log("ok", cases.length);

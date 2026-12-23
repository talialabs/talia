// What upstream does when a shell command has ended (PullRequestSyncReactor.ts,
// `linkCreatedChangeRequests` and `reopenWatchedChecks`): the commands it sends,
// for inputs written by hand and for many put together from pieces by a seeded
// generator. `tests/it/commands.rs` runs them again.

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Queue = await pkg("effect/Queue");
const Stream = await pkg("effect/Stream");
const TestClock = await pkg("effect/testing/TestClock");
const SecureRandom = await pkg("effect/crypto/SecureRandom");
const orchestration = "apps/server/src/orchestration-v2";
const Reactor = await file(`${orchestration}/PullRequestSyncReactor.ts`);
const Orchestrator = await file(`${orchestration}/Orchestrator.ts`);
const ProjectionStore = await file(`${orchestration}/ProjectionStore.ts`);
const PullRequestService = await file("apps/server/src/pullRequest/PullRequestService.ts");
const GitManager = await file("apps/server/src/git/GitManager.ts");

const gh = (n, repo = "acme/app") => `https://github.com/${repo}/pull/${n}`;
const gl = (n) => `https://gitlab.com/acme/group/app/-/merge_requests/${n}`;
const src = (n) => `https://source.tanstack.com/@acme/app/pull/${n}`;

const byHand = [
  ["gh pr create --fill", gh(4)],
  ["gh pr new --fill", `${gh(4)}\n`],
  ["gh  pr\tcreate", `  ${gh(4)}\t \n`],
  ["gh pr create --fill", `Creating pull request\r\n${gh(4)}\r\n`],
  ["gh pr create --fill", `see ${gh(4)}`],
  ["gh pr create --fill", `${gh(4)} is new`],
  ["gh pr create --fill", ""],
  ["gh pr create --fill", `${gh(4)}/files`],
  ["gh pr create --fill", `${gh(4)}?a=1#b`],
  ["gh pr create --fill", "https://github.com/ACME/App/pull/4"],
  ["gh pr create --fill", "http://github.example.com/acme/app/pull/4"],
  ["gh pr create --fill", `${gh(4)}\n${gh(4)}/files\nhttps://github.com/Acme/app/pull/4`],
  ["gh pr create --fill", `${gh(4)}\u2028${gh(5)}`],
  ["gh pr create --fill", `\u00a0${gh(4)}`],
  ["gh pr create --fill", gl(4)],
  ["glab mr create --fill", gl(4)],
  ["glab mr new", `!4 A change\n ${gl(4)}\n`],
  ["glab mr create", gh(4)],
  ["glab mr create", "https://git.example.com/a/b/c/-/merge_requests/8"],
  ["src pr create", src(4)],
  ["src pr new", src(4)],
  ["src pr create", gh(4)],
  ["fj pr create", "https://codeberg.org/acme/app/pulls/4"],
  ["az repos pr create", "https://dev.azure.com/a/b/_git/c/pullrequest/4"],
  ["gh pr create && glab mr create", `${gh(4)}\n${gl(5)}`],
  ["gh pr create; gh pr create", `${gh(4)}\n${gh(5)}`],
  ["gh pr create;gh pr create", `${gh(4)}\n${gh(5)}`],
  ["gh pr create|gh pr create|gh pr create", `${gh(4)}\n${gh(5)}\n${gh(6)}`],
  ["gh pr create", `${gh(4)}\n${gh(5)}`],
  ["gh pr create#x", gh(4)],
  ["gh pr create-x", gh(4)],
  ["gh pr created", gh(4)],
  ["gh pr create)", gh(4)],
  ['echo "gh pr create"', gh(4)],
  ["echo gh pr create", gh(4)],
  ["echo 'a;gh pr create'", gh(4)],
  ["# gh pr create", gh(4)],
  ["a#;gh pr create", gh(4)],
  ["true #;gh pr create", gh(4)],
  ["true # it's\ngh pr create", gh(4)],
  ["GH_TOKEN=x gh pr create", gh(4)],
  ["GH_TOKEN='a b' gh pr create", gh(4)],
  ["env A=1 time gh pr create", gh(4)],
  ["timeout 60 gh pr create", gh(4)],
  ["timeout -k 5 60 gh pr create", gh(4)],
  ["nohup gh pr create", gh(4)],
  ["sudo gh pr create", gh(4)],
  ["url=$(gh pr create --fill); echo $url", gh(4)],
  ["url=`gh pr create --fill`; echo $url", gh(4)],
  ['url="$(gh pr create --fill)"; echo $url', gh(4)],
  ["(gh pr create)", gh(4)],
  ["{ gh pr create; }", gh(4)],
  ["if true; then gh pr create; else gh pr new; fi", gh(4)],
  ["for a in 1 2; do gh pr create; done", gh(4)],
  ["undo gh pr create", gh(4)],
  ["! gh pr create", gh(4)],
  ["cd a && gh pr create --title 'a' || true", gh(4)],
  ["gh pr create \\\n --title x \\\n --fill", gh(4)],
  ["gh \\\npr create", gh(4)],
  ["gh pr view 4 && gh pr create", gh(4)],
  ["gh pr view #4 && gh pr create", gh(4)],
  ["gh pr view 44 && gh pr create", gh(4)],
  ["gh pr view 14; gh pr create", gh(4)],
  ["gh pr view 4x; gh pr create", gh(4)],
  ["gh pr view --number=4; gh pr create", gh(4)],
  [`printf '${gh(4)}\\n'; gh pr create`, gh(4)],
  [`printf '%s' "4"; gh pr create`, gh(4)],
  [`echo ${gh(4)}; gh pr create`, `${gh(4)}\n${gh(5)}`],
  ["gh pr create --title 'closes 4'", gh(4)],
  ["sleep 4\u00a0; gh pr create", gh(4)],
  ["gh pr list; gh pr create", gh(4)],
  ["gh pr status && gh pr create", gh(4)],
  ["gh search prs x; gh pr create", gh(4)],
  ["gh api user; gh pr create", gh(4)],
  ["gh pr create | gh api -", gh(4)],
  ["glab mr list; glab mr create", gl(4)],
  ["glab api x; glab mr create", gl(4)],
  ["gh pr lists; gh pr create", gh(4)],
  ["echo 'gh pr list'; gh pr create", gh(4)],
  ["gh pr create --body 'gh pr list'", gh(4)],
  ["gh pr create --body \"see gh api\"", gh(4)],
  ["gh pr create --body \"$(cat <<'EOF'\nA 5\" margin; gh pr list\nEOF\n)\"", gh(4)],
  ["gh pr create --body \"$(cat <<'EOF'\nA 5\" margin; gh pr list\nEOF\n)\" && gh pr list", gh(4)],
  ["cat <<EOF > a\ngh pr create\nEOF", gh(4)],
  ["cat <<EOF > a; gh pr create\n4\nEOF", gh(4)],
  ["cat <<EOF | gh pr create -F -\n4\nEOF", gh(4)],
  ["gh pr create -F - <<EOF\n4 gh pr list\nEOF", gh(4)],
  ["gh pr create -F - <<-  \"EOF\"\n\t4 gh pr list\n\tEOF\necho 5", `${gh(4)}`],
  ["cat <<A <<B; gh pr create\n4\nA\n5\nB\n", gh(4)],
  ["cat <<A <<B; gh pr create\n4\nA\n5\nB\n", gh(5)],
  ["cat <<A\n1\nA\ngh pr create <<B\n4\nB\necho 5", gh(4)],
  ["cat <<EOF\nnever closed\ngh pr create", gh(4)],
  ["cat <<'EOF\ngh pr create\nEOF", gh(4)],
  ["cat <<< x; gh pr create", gh(4)],
  ["cat <<<EOF\ngh pr create\nEOF", gh(4)],
  ["echo $((1<<2)); gh pr create", gh(4)],
  ["echo $'it\\'s; gh pr list'; gh pr create", gh(4)],
  ["echo $'open; gh pr create", gh(4)],
  ["echo 'open; gh pr create", gh(4)],
  ['echo "open; gh pr create', gh(4)],
  ['echo "a \\" b"; gh pr create', gh(4)],
  ['echo "é \\é $(é <<EOF\né"\nEOF\n)" é; gh pr create', gh(4)],
  ["echo \\; gh pr create", gh(4)],
  ["echo \\\\; gh pr create", gh(4)],
  ["echo 😀 \\😀; gh pr create", gh(4)],
  ["\u00a0gh pr create", gh(4)],
  ["\ufeffgh pr create", gh(4)],
  ["\u0085gh pr create", gh(4)],
  ["a\u00a0#;gh pr create", gh(4)],
  ["sh -c 'gh pr create'", gh(4)],
  ["bash -lc 'gh pr create'", gh(4)],
  ["/bin/zsh -lc \"gh pr create --title \\\"a b\\\"\"", gh(4)],
  ["/bin/zsh -lc \"gh pr create --title \"'`x`'\" y\"", gh(4)],
  ["/usr/bin/env bash -lc 'gh pr create'", gh(4)],
  ["bash -c gh\\ pr\\ create", gh(4)],
  ["bash -c 'gh pr create", gh(4)],
  ["bash -c 'echo 4; gh pr create' x 5", gh(4)],
  ["bash -c 'gh pr create' && gh pr create", `${gh(4)}\n${gh(5)}`],
  ["fish -c 'gh pr create'", gh(4)],
  ["bash -lc \"cat <<'EOF' > a\ngh pr create\nEOF\ngit push\"", gh(4)],
  ["git push", ""],
  ["git push origin feature", ""],
  ["git -C /a push", ""],
  ["git -c a=b -C /a push", ""],
  ["git --no-pager push", ""],
  ["git pushx", ""],
  ["git push; true", ""],
  ["git push|tail", ""],
  ["git push>a", ""],
  ["git commit -m 'git push'", ""],
  ["git commit -m \"x\" && git push -f", ""],
  ["gh stack push", ""],
  ["gh stack submit --auto", ""],
  ["gh stack sync", ""],
  ["cafe stack submit", ""],
  ["cafe stack push", ""],
  ["jj git push", ""],
  ["jj git fetch", ""],
  ["echo git push", ""],
  ["cat <<'EOF' > /tmp/msg && git push\nmsg\nEOF", ""],
  ["cat <<'EOF'\n&& git push\nEOF", ""],
  ["/bin/zsh -lc \"git push -u origin feature 2>&1 | tail -2 && gh pr create --fill\"", `remote:  ${gh("new/feature")}\n${gh(4)}`],
  ["git add . && git commit -m \"$(cat <<'EOF'\nIt's 5\" wide\n\nEOF\n)\" && git push", ""],
];

// The numbers the generator draws are its own (mulberry32), so that a second
// recording is the same.
let seed = 20231114;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const pick = (list) => list[Math.floor(random() * list.length)];
const PIECES = [
  "gh pr create", "gh pr create", "gh pr create", "glab mr create", "git push", "git push", "gh pr view 4",
  "gh pr list", "echo", "4", "5", "#4", " ", " ", " ", "\n", "\n", ";", ";", "&&", "|", "||", "'", "'", '"', '"',
  "`", "$(", "$'", ")", "(", "\\", "#", " # ", "<<EOF", "<<'EOF'", '<<-"EOF"', "<<<", "\nEOF\n", "\nEOF\n", "<<B", "\nB\n",
  "A=1 ", "env ", "timeout 5 ", "then ", "do ", "{", "é", "\u00a0", gh(4), "x",
];
const LINES = [gh(4), gh(5), gh(12), gl(4), "text", ` ${gh(4)} `, `x ${gh(5)}`, ""];
const made = Array.from({ length: 2500 }, () => {
  const pieces = Array.from({ length: 2 + Math.floor(random() * 14) }, () => pick(PIECES));
  let input = pieces.join(pick(["", " ", ""]));
  if (random() < 0.7) input += pick(["; ", "\n", " "]) + pick(["gh pr create --fill", "gh pr create", "git push"]);
  const wrap = random();
  if (wrap < 0.1) input = `/bin/zsh -lc '${input}'`;
  else if (wrap < 0.2) input = `bash -c "${input.replace(/(["\\$`])/gu, "\\$1")}"`;
  const output = Array.from({ length: 1 + Math.floor(random() * 2) }, () => pick(LINES)).join("\n");
  return [input, output];
});

const threads = new Map(
  [
    ["watching", [{ number: 9, watch: { intent: "merge" } }]],
    ["linked", [{ number: 9 }]],
  ].map(([id, pullRequests]) => [id, { id, pullRequests }]),
);

const answers = await Effect.runPromise(
  Effect.gen(function* () {
    const events = yield* Queue.unbounded();
    let sent = [];
    const orchestrator = {
      streamReactorEvents: () => Stream.fromQueue(events),
      dispatch: (command) => Effect.sync(() => void sent.push(command)),
    };
    const projections = {
      getThreadsWithPullRequests: (only) =>
        Effect.sync(() => (threads.has(only) ? [threads.get(only)] : [])),
    };
    const reactor = yield* Reactor.make.pipe(
      Effect.provide(
        Layer.mergeAll(
          Layer.succeed(Orchestrator.OrchestratorV2, orchestrator),
          Layer.succeed(ProjectionStore.ProjectionStoreV2, projections),
          Layer.succeed(PullRequestService.PullRequestService, { subscribeStateChanges: Effect.succeed(Stream.empty) }),
          Layer.succeed(SecureRandom.SecureRandom, SecureRandom.make((size) => new Uint8Array(size).fill(1))),
          Layer.succeed(GitManager.GitManager, { subscribePullRequestStateChanges: Effect.succeed(Stream.empty) }),
        ),
      ),
    );
    yield* reactor.start();
    const ask = (threadId, status, input, output) =>
      Effect.gen(function* () {
        sent = [];
        const payload = { type: "command_execution", id: "item-1", status, input };
        if (output !== null) payload.output = output;
        yield* Queue.offer(events, { type: "turn-item.updated", threadId, payload });
        for (let i = 0; i < 60; i++) yield* Effect.yieldNow;
        return JSON.parse(JSON.stringify(sent));
      });
    const whole = [];
    for (const [threadId, status] of [
      ["watching", "completed"], ["watching", "failed"], ["watching", "cancelled"], ["watching", "interrupted"],
      ["watching", "running"], ["watching", "pending"], ["watching", "waiting"], ["linked", "completed"], ["none", "completed"],
    ]) {
      const input = "git push && gh pr create";
      whole.push({ threadId, status, input, output: gh(4), sent: yield* ask(threadId, status, input, gh(4)) });
    }
    whole.push({ threadId: "linked", status: "completed", input: "gh pr create", output: null, sent: yield* ask("linked", "completed", "gh pr create", null) });
    const read = [];
    for (const [input, output] of [...byHand, ...made]) {
      const commands = yield* ask("watching", "completed", input, output);
      const links = commands.filter((it) => it.type === "thread.pull-request.link");
      const pushes = commands.length > links.length;
      read.push([input, output, links.map((it) => [it.host, it.repository, it.number, it.url]), pushes]);
    }
    return { whole, read };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer())),
);
const counts = { cases: answers.read.length, linked: 0, pushes: 0 };
for (const [, , links, pushes] of answers.read) {
  counts.linked += links.length > 0 ? 1 : 0;
  counts.pushes += pushes ? 1 : 0;
}
console.log(counts, answers.whole.map((it) => [it.threadId, it.status, it.sent.length].join(" ")));
writeExpected("commands", answers);

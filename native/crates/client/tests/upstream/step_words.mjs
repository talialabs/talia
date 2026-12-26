// Writes expected/step_words.json: the words and the sign of one step as the `refurnish` fork of the
// web app tells them: alone in a finished turn, in an opened group, as what a turn does right now,
// and in the line of a group of which it is the last; and expected/program_names.json: the program a
// command is told by while it runs. `node step_words.mjs`; see refurnish.mjs.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withTimeline } from "./refurnish_timeline.mjs";

const ROOT = "/home/someone/garden";
const at = (seconds) => new Date(Date.UTC(2026, 11, 21, 9, 0, 0) + seconds * 1000).toISOString();
const step = (type, rest, status = "completed") => ({ type, status, title: null, ...rest });
const command = (input, exitCode = 0, status = "completed", rest = {}) =>
  step("command_execution", { input, output: "", ...(status === "running" ? {} : { exitCode }), ...rest }, status);
const edit = (status = "completed", rest = {}) =>
  step(
    "file_change",
    { fileName: "beds/north.md", diffStr: "@@ -1 +1 @@\n-peas\n+beans\n", additions: 1, deletions: 1, ...rest },
    status,
  );
const web = (rest, status = "completed") => step("web_search", { patterns: [], results: [], ...rest }, status);
const files = (rest, status = "completed") => step("file_search", { pattern: "beans", results: [], ...rest }, status);
const tool = (toolName, input = {}, status = "completed", rest = {}) =>
  step("dynamic_tool", { toolName, input, output: "ok", ...rest }, status);

const STEPS = {
  "a command": command("cargo test --all"),
  "a command that failed": command("cargo test --all", 1),
  "a command whose call failed": command("cargo test", 1, "failed"),
  "a command of no single program": command("(cd beds; ls) | wc", 1),
  "a command with a description": command("cargo test", 0, "completed", { title: "Run the tests" }),
  "a command under way": command("cargo test", 0, "running"),
  "a cancelled command": command("cargo test", 0, "cancelled"),
  "a file change": edit(),
  "a file change that failed": edit("failed"),
  "a file change under way": edit("running"),
  "a cancelled file change": edit("cancelled"),
  "a file change by its whole path": edit("completed", { fileName: `${ROOT}/beds/north.md` }),
  "a change of two files": edit("completed", {
    changes: [
      { path: "beds/north.md", operation: "update" },
      { path: "beds/south.md", operation: "create" },
    ],
  }),
  "a change of one file twice": edit("completed", {
    changes: [
      { path: "beds/north.md", operation: "update" },
      { path: "beds/north.md", operation: "update" },
    ],
  }),
  "a web search": web({ patterns: ["when to plant beans"] }),
  "a web search with an address": web({ patterns: ["https://garden.example/beans"] }),
  "a web search with two": web({ patterns: ["beans", "peas"] }),
  "a web search of nothing told": web({}),
  "a web search with a title": web({ title: "Web search", patterns: ["https://garden.example/beans"] }),
  "a web search titled as it was done": web({ title: "Searched the web", patterns: ["beans"] }),
  "a web search that failed": web({ patterns: ["beans"] }, "failed"),
  "a web search under way": web({ patterns: ["beans"] }, "running"),
  "a code search": files({}),
  "a code search with a title": files({ title: "Searched beans in beds" }),
  "a glob": files({ pattern: "**/*.md", title: "Searched files **/*.md" }),
  "a glob in a folder": files({ pattern: "**/*.md", title: "Searched files **/*.md in beds" }),
  "a read": tool("Read", { file_path: `${ROOT}/beds/north.md` }),
  "a read that failed": tool("Read", { file_path: `${ROOT}/beds/north.md` }, "failed"),
  "a picture looked at": tool("view_image", { path: `${ROOT}/beds/north.png` }),
  "a picture looked at by imageView": tool("imageView", { path: `${ROOT}/beds/north.png` }),
  "a picture shown": tool("view_image", { path: `${ROOT}/beds/north.png` }, "completed", {
    viewedImagePath: `${ROOT}/beds/north.png`,
  }),
  "a picture shown, named only by the server": tool("view_image", { detail: "high" }, "completed", {
    viewedImagePath: `${ROOT}/beds/north.png`,
  }),
  "a picture that was not shown": tool("view_image", { path: `${ROOT}/beds/north.png` }, "failed", {
    viewedImagePath: `${ROOT}/beds/north.png`,
  }),
  "a picture looked at by Read": tool("Read", { file_path: `${ROOT}/beds/north.png` }),
  "a tool": tool("plant", { bed: "north" }),
  "a tool that failed": tool("plant", { bed: "north" }, "failed"),
};
const COMMANDS = [
  "ls",
  "cd beds && ls",
  "cd beds; cargo test",
  "cargo test && cargo fmt",
  "cargo test | tail -5",
  "WATER=1 cargo test",
  "WATER='a b' cargo test",
  "env WATER=1 cargo test",
  "npm run lint",
  "pnpm test",
  "npx vitest run",
  "sudo ls",
  "timeout 30 cargo test",
  "/usr/bin/git status",
  "git status > beds.txt",
  "bash -c 'cargo test'",
  "/bin/bash -lc \"cd beds && cargo test\"",
  "bash plant.sh",
  "for bed in 1 2; do echo $bed; done",
  "sleep 5; ls",
  'echo "a && b"',
  "python3 - <<'END'\nprint(1)\nEND",
  "(cd beds; ls) | wc",
  "$GARDEN run",
  "./scripts/heavy cargo test",
  "set -e; ls",
  "export WATER=1; ls",
  "cd beds",
  "cd beds || exit 1; ls",
  "if true; then ls; fi",
  "time ls",
  "nohup ls &",
  "git log --oneline -5 2>&1 | head",
  "test -f beds && cat beds",
  "[ -f beds ] && cat beds",
  "ls\ncat beds",
  "# list them\nls",
  "WATER=$(git rev-parse HEAD); echo $WATER",
  "true",
  "source beds.sh; ls",
  ". ./beds.sh && ls",
  "command ls",
  "exec ls",
  "WATER=1; ls",
  "rg \"peas|beans\" beds",
  "! grep peas beds",
  "`ls`",
  "",
  "pushd beds && ls",
  "unset WATER; ls",
  ": ; ls",
  "exit 1",
  "false; ls",
  "alias l=ls; ls",
  "umask 022; ls",
  "trap 'rm peas' EXIT; ls",
  "[[ -f beds ]] && ls",
  "shopt -s globstar; ls",
  "printf x",
  "wait; ls",
  "&> beds.txt ls",
  "ls beds\\ north",
  "2>/dev/null ls",
  "2> beds.txt ls",
  "exec 2>&1; cargo test",
  ">&2 echo x",
  "popd; ls",
  "read bed; ls",
  'eval "$(ssh-agent)"; ls',
  "declare -a beds; ls",
  "type ls; ls",
  "sleep 1 & ls",
];
const BEFORE = command("ls beds");

const items = (parts) =>
  parts.map((part, index) => ({
    id: `c${index}`,
    threadId: "t",
    runId: "r1",
    nodeId: null,
    ordinal: index,
    startedAt: at(index * 3),
    completedAt: part.status === "running" ? null : at(index * 3 + 2),
    updatedAt: at(index * 3 + 2),
    ...part,
  }));

await withTimeline((code) => {
  const time = (value) => value && code.DateTime.makeUnsafe(value);
  const entries = (list) =>
    code.deriveTimelineEntriesFromVisibleTurnItems({
      visibleTurnItems: list.map((one, position) => ({
        visibility: "local",
        sourceThreadId: "t",
        sourceItemId: one.id,
        position,
        item: { ...one, startedAt: time(one.startedAt), completedAt: time(one.completedAt), updatedAt: time(one.updatedAt) },
      })),
      optimisticMessages: [],
      attempts: [],
    });
  const rows = (list, running) =>
    code.deriveMessagesTimelineRows({
      timelineEntries: entries(list),
      latestRun: { runId: "r1", status: running ? "running" : "interrupted", startedAt: at(0), completedAt: running ? null : at(9) },
      isWorking: running,
      activeTurnStartedAt: at(0),
      ...(running ? { composerStatus: true, unsettledRunId: "r1", activeRunId: "r1" } : {}),
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      toolCallVisibility: "showAll",
      expandedRunIds: new Set(["r1"]),
    });
  const cases = Object.entries(STEPS).map(([name, part]) => {
    const alone = items([part]);
    const two = items([BEFORE, part]);
    const [entry] = entries(alone).map((one) => one.entry);
    const failed = code.workEntryDisplayIndicatesToolFailure(entry);
    const single = rows(alone, false).find((row) => row.kind === "work");
    const live = rows(two, true).find((row) => row.kind === "work-live");
    const group = rows(two, false).find((row) => row.kind === "work-toggle");
    return {
      name,
      item: alone[0],
      action: code.toolGroupAction(entry),
      failed,
      single: single && (single.displayLabel ?? code.workEntryDisplayLabel(entry, ROOT)),
      member: code.workEntryDisplayLabel(entry, ROOT),
      live: live ? code.liveWorkEntryLabel(live.entry, ROOT, live.active) : null,
      group: group ? { words: group.summary, failed: group.hasFailure === true } : null,
    };
  });
  const programs = COMMANDS.map((command) => ({ command, program: code.commandProgramName(command) }));
  writeFileSync(join(import.meta.dirname, "expected/program_names.json"), `${JSON.stringify(programs, null, 1)}\n`);
  writeFileSync(join(import.meta.dirname, "expected/step_words.json"), `${JSON.stringify(cases, null, 1)}\n`);
});

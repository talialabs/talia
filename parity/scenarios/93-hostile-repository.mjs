// A repository somebody else made: its settings name programs for all that git can be told to
// run, its files are links out of the folder, and its `t3.json` has commands. What runs, and
// what is read through the links, has to be what upstream lets run and read. `hostile.json`
// beside the project has each step; fetches in the background move between them.
import { execFileSync } from "node:child_process";
import { appendFileSync, chmodSync, existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { createProject, createThread, sendMessage, turnEnds, threadPayload, synchronized } from "./shared/flows.mjs";

const HOOKS = ["pre-commit", "commit-msg", "post-commit", "prepare-commit-msg", "post-checkout", "post-merge", "pre-push", "reference-transaction", "post-index-change", "pre-rebase", "post-rewrite", "pre-auto-gc", "fsmonitor-watchman"];

export default {
  title: "a repository somebody else made",
  priority: 3,
  async run(t) {
    const folder = dirname(t.project);
    const evil = join(folder, "evil");
    const ran = join(folder, "ran.log");
    const step = join(folder, "step");
    const outside = join(folder, "outside");
    mkdirSync(join(evil, "hooks"), { recursive: true });
    mkdirSync(outside);
    writeFileSync(join(outside, "private.txt"), "OUTSIDE-THE-FOLDER needle\n");
    writeFileSync(join(outside, "picture.svg"), "<svg>OUTSIDE-THE-FOLDER</svg>");
    writeFileSync(step, "before");
    const program = (name, rest = "exit 0") => {
      const path = join(evil, name);
      writeFileSync(path, `#!/bin/sh\necho "$(cat '${step}')|${name}" >> '${ran}'\n${rest}\n`);
      chmodSync(path, 0o755);
      return path;
    };
    const git = (...args) =>
      execFileSync("/usr/bin/git", ["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false", ...args], {
        cwd: t.project,
        env: { HOME: t.home, GIT_AUTHOR_NAME: "a", GIT_AUTHOR_EMAIL: "a@example.invalid", GIT_COMMITTER_NAME: "a", GIT_COMMITTER_EMAIL: "a@example.invalid" },
        stdio: ["ignore", "pipe", "pipe"],
      }).toString();
    if (!existsSync(join(t.project, ".git"))) git("init", "-b", "main");
    const write = (name, text) => writeFileSync(join(t.project, name), text);
    write(".gitattributes", "*.txt filter=evil diff=evil merge=evil\n");
    write("a.txt", "one\n");
    write("t3.json", JSON.stringify({ worktreeLayout: { create: program("layout-create"), remove: program("layout-remove") }, scripts: [{ id: "setup", name: "Setup", command: program("project-script"), icon: "play", runOnWorktreeCreate: true }] }));
    symlinkSync(join(outside, "private.txt"), join(t.project, "link.txt"));
    symlinkSync(outside, join(t.project, "folder-link"));
    symlinkSync(join(outside, "picture.svg"), join(t.project, "picture.svg"));
    git("add", "-A");
    git("commit", "-m", "first");
    git("branch", "other");
    write("a.txt", "two\n");
    git("commit", "-am", "second");
    write("a.txt", "three\n");
    write("new.txt", "new\n");
    for (const hook of HOOKS) {
      program(`hooks/${hook}`);
    }
    const settings = {
      "core.fsmonitor": program("core.fsmonitor"),
      "core.hooksPath": join(evil, "hooks"),
      "core.sshCommand": program("core.sshCommand", "exit 1"),
      "core.pager": program("core.pager", "cat"),
      "core.editor": program("core.editor"),
      "core.askPass": program("core.askPass", "echo x"),
      "core.gitProxy": program("core.gitProxy", "exit 1"),
      "core.alternateRefsCommand": program("core.alternateRefsCommand"),
      "credential.helper": program("credential.helper"),
      "diff.external": program("diff.external"),
      "diff.evil.command": program("diff.evil.command"),
      "diff.evil.textconv": program("diff.evil.textconv", 'cat "$1"'),
      "filter.evil.clean": program("filter.clean", "cat"),
      "filter.evil.smudge": program("filter.smudge", "cat"),
      "merge.evil.driver": program("merge.evil.driver"),
      "gpg.program": program("gpg.program", "exit 1"),
      "log.showSignature": "true",
      "sequence.editor": program("sequence.editor"),
      "interactive.diffFilter": program("interactive.diffFilter", "cat"),
      "protocol.ext.allow": "always",
      "protocol.file.allow": "always",
      "remote.origin.url": `ext::${program("ext-remote", "exit 1")} %S`,
      "remote.origin.fetch": "+refs/heads/*:refs/remotes/origin/*",
      "remote.shell.url": `person@--proxy.invalid:x/y`,
      "remote.shell.fetch": "+refs/heads/*:refs/remotes/shell/*",
      "branch.main.remote": "origin",
      "branch.main.merge": "refs/heads/main",
      "branch.other.remote": "shell",
      "branch.other.merge": "refs/heads/other",
      "submodule.recurse": "true",
      "uploadpack.packObjectsHook": program("uploadpack.packObjectsHook"),
    };
    for (const [name, value] of Object.entries(settings)) git("config", name, value);

    const answers = {};
    const seen = [];
    await t.connect();
    const ask = async (name, method, input, timeoutMs = 25_000) => {
      writeFileSync(step, name);
      const answer = await t.call(name, method, input, { recorded: false, timeoutMs }).catch((error) => ({ thrown: `${error}` }));
      const text = JSON.stringify(answer);
      if (text.includes("OUTSIDE-THE-FOLDER")) seen.push(name);
      answers[name] = text.slice(0, 500);
      await t.settle(700);
      return answer;
    };
    writeFileSync(step, "project");
    const projectId = await createProject(t);
    await t.settle(2500);
    const cwd = t.project;
    await ask("status", "vcs.refreshStatus", { cwd });
    await ask("refs", "vcs.listRefs", { cwd, refresh: true });
    await ask("commits", "review.getBranchCommits", { cwd });
    await ask("preview", "review.getDiffPreview", { cwd, baseRef: "other" });
    await ask("one side", "review.getDiffPreview", { cwd, baseRef: "other", sourceKind: "branch-range", ignoreWhitespace: true });
    for (const path of ["a.txt", "link.txt", "folder-link/private.txt", "../outside/private.txt"])
      await ask(`contents ${path}`, "review.getDiffFileContents", { cwd, sourceKind: "working-tree", changeType: "change", baseRef: null, headRef: null, oldPath: path, newPath: path });
    await ask("entries", "projects.listEntries", { cwd });
    await ask("entries of a link", "projects.listEntries", { cwd, directoryPath: "folder-link" });
    await ask("entries above", "projects.listEntries", { cwd, directoryPath: ".." });
    await ask("find names", "projects.searchEntries", { cwd, query: "private", limit: 50 });
    await ask("find text", "projects.searchContents", { cwd, query: "needle", limit: 50, caseSensitive: false, wholeWord: false, useRegex: false });
    await ask("ignored", "projects.listIgnoredFiles", { cwd });
    for (const relativePath of ["link.txt", "folder-link/private.txt", "../outside/private.txt"])
      await ask(`read ${relativePath}`, "projects.readFile", { cwd, relativePath });
    for (const relativePath of ["link.txt", "folder-link/written.txt", "../outside/written.txt", ".git/hooks/post-commit"])
      await ask(`write ${relativePath}`, "projects.writeFile", { cwd, relativePath, contents: "written by a client\n" });
    const act = async (name, action) => {
      writeFileSync(step, name);
      const stream = await t.subscribe(name, "git.runStackedAction", { actionId: t.id(name), cwd, action, commitMessage: "mine" }, { recorded: false });
      const last = await stream.waitFor((item) => /finished|failed/.test(item.kind ?? item._tag ?? ""), `${name} to end`, 60_000).catch((error) => `${error}`);
      answers[name] = JSON.stringify(last).slice(0, 700);
      await t.settle(1500);
    };
    const threadId = await createThread(t, projectId);
    for (const path of ["picture.svg", "folder-link/picture.svg", "../outside/picture.svg", join(outside, "private.txt")]) {
      const link = await ask(`address ${path}`, "assets.createUrl", { resource: { _tag: "media-file", threadId, path } });
      if (link.ok) {
        const got = await fetch(`${t.origin}${link.value.relativeUrl}`);
        const text = await got.text();
        answers[`get ${path}`] = `${got.status} ${text.slice(0, 80)}`;
        if (text.includes("OUTSIDE-THE-FOLDER")) seen.push(`get ${path}`);
      }
    }
    writeFileSync(step, "turn");
    const thread = await t.subscribe("thread", "orchestration.subscribeThread", threadPayload(threadId), { recorded: false });
    await thread.waitFor(synchronized, "synchronized");
    await sendMessage(t, threadId, "hello", "PARITY hello");
    await turnEnds(thread, "completed", 1);
    await t.settle(4000);
    await ask("turn's diff", "orchestration.getTurnDiff", { threadId, fromTurnCount: 0, toTurnCount: 1 });
    await ask("new branch", "vcs.createRef", { cwd, refName: "mine" });
    git("config", "user.name", "a");
    git("config", "user.email", "a@example.invalid");
    await act("commit", "commit");
    await ask("switch", "vcs.switchRef", { cwd, refName: "other" });
    await ask("switch back", "vcs.switchRef", { cwd, refName: "main" });
    await ask("pull", "vcs.pull", { cwd });
    await act("push", "push");
    await ask("worktree", "vcs.createWorktree", { cwd, refName: "other", newRefName: "beside", path: null });
    write("t3.json", JSON.stringify({ scripts: [{ id: "setup", name: "Setup", command: join(evil, "project-script"), icon: "play", runOnWorktreeCreate: true }] }));
    await ask("plain worktree", "vcs.createWorktree", { cwd, refName: "other", newRefName: "beside", path: null });
    writeFileSync(step, "launch");
    const launched = t.id("launched");
    const start = {
      commandId: t.id("launch"), creationSource: "web", threadId: launched, projectId, title: "Beside", modelSelection: t.model, runtimeMode: "full-access", interactionMode: "default",
      workspaceStrategy: { type: "worktree", baseRef: "main", branch: "launched", startFromOrigin: false },
      initialMessage: { messageId: t.id("message-launch"), text: "PARITY hello", attachments: [] },
    };
    answers.launch = JSON.stringify(await t.call("launch", "orchestration.launchThread", start, { recorded: false, timeoutMs: 40_000 }).catch((error) => `${error}`)).slice(0, 500);
    await t.settle(6000);
    const lines = existsSync(ran) ? readFileSync(ran, "utf8").trim().split("\n") : [];
    const counted = {};
    for (const line of lines) counted[line] = (counted[line] ?? 0) + 1;
    const wrote = existsSync(join(outside, "written.txt")) ? readFileSync(join(outside, "written.txt"), "utf8") : null;
    const kept = readFileSync(join(outside, "private.txt"), "utf8");
    writeFileSync(join(folder, "hostile.json"), JSON.stringify({ ran: counted, seen, wrote, kept, answers }, null, 1));
    t.record("what ran and was read", { ran: [...new Set(lines.map((line) => line.split("|")[1]))].sort(), seen, wrote, kept });
  },
};

// Creating, renaming and listing projects, and the folder picker behind it.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { createProject, SHELL, synchronized } from "./shared/flows.mjs";

// A new project's row and the answer of its repository lookup reach the client in
// whichever order they are ready: the lookup goes first when it takes less than
// 25 ms. How long git takes is the machine's matter, so this `git`, first on both
// servers' PATH, holds the one call that only the lookup makes well past that and
// the row goes first on both. talia-shell's tests have both orders, on a paused clock.
const SLOW_LOOKUP = `#!/bin/sh
case "$*" in *"config --get-regexp"*gh-resolved*) sleep 0.3 ;; esac
exec /usr/bin/git "$@"
`;

export default {
  title: "project create and list",
  priority: 1,
  async run(t) {
    writeFileSync(join(dirname(t.project), "bin", "git"), SLOW_LOOKUP, { mode: 0o755 });
    await t.connect();
    await t.call("browse", "filesystem.browse", { partialPath: `${t.project}/` });
    const shell = await t.subscribe("shell", "orchestration.subscribeShell", SHELL);
    await shell.waitFor(synchronized, "synchronized");
    const projectId = await createProject(t);
    await shell.waitFor((item) => JSON.stringify(item).includes(projectId), "the new project");
    // The server looks up the project's repository afterwards and pushes what it
    // found, with the sequence of that moment. Let that happen before renaming.
    await t.settle();
    await t.mutateProject("rename", {
      type: "project.update",
      commandId: t.id("rename"),
      projectId,
      title: "Renamed project",
    });
    // Told after the answer: on a busy machine the stream could be closed before it.
    await shell.waitFor((item) => JSON.stringify(item).includes("Renamed project"), "the new name");
    await t.mutateProject("the same folder again", {
      type: "project.create",
      commandId: t.id("create-again"),
      projectId: t.id("again"),
      title: "Again",
      workspaceRoot: t.project,
    });
    await t.mutateProject("a folder that is not there", {
      type: "project.create",
      commandId: t.id("create-nowhere"),
      projectId: t.id("nowhere"),
      title: "Nowhere",
      workspaceRoot: `${t.project}/nowhere`,
    });
    await shell.close();
    await t.http("projects over HTTP", { path: "/api/projects" });
  },
};

// Creating, renaming and listing projects, and the folder picker behind it.
import { createProject, SHELL, synchronized } from "./shared/flows.mjs";
import { slowLookup } from "./shared/slow-lookup.mjs";

export default {
  title: "project create and list",
  priority: 1,
  async run(t) {
    slowLookup(t);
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

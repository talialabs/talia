// What a person opens of a workflow Claude runs itself: the script file it
// wrote, read only from Claude's own folder; and the work of a subagent's own
// helpers, of which Claude's have none to read this way.
import { chmodSync, mkdirSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { openThread } from "./shared/flows.mjs";

export default {
  title: "workflow scripts and native child work",
  priority: 2,
  async run(t) {
    await t.connect();
    const read = (label, scriptPath) => t.call(label, "orchestration.getWorkflowScript", { threadId, scriptPath });
    const { threadId, thread } = await openThread(t);
    const root = join(t.home, ".claude", "projects");
    await read("no folder yet", join(t.home, "script.js"));

    const inside = join(root, "parity");
    mkdirSync(join(inside, "folder.js"), { recursive: true });
    const put = (name, contents) => {
      writeFileSync(join(inside, name), contents);
      return join(inside, name);
    };
    const script = put("script.js", "export const meta = { name: 'parity' };\n");
    // The cap falls inside the last character, which is left out.
    const long = put("long.js", `${"a".repeat(256 * 1024 - 1)}é and more\n`);
    const exact = put("exact.js", "b".repeat(256 * 1024));
    const text = put("notes.txt", "notes\n");
    const closed = put("closed.js", "closed\n");
    chmodSync(closed, 0o000);
    const outside = join(t.home, "outside.js");
    writeFileSync(outside, "outside\n");
    symlinkSync(outside, join(inside, "escapes.js"));
    symlinkSync(text, join(inside, "renamed.js"));
    symlinkSync(script, join(t.home, "shortcut.js"));

    await read("a script", script);
    await read("a long one", long);
    await read("one of the cap's length", exact);
    await read("by a link from outside", join(t.home, "shortcut.js"));
    await read("a relative path", "script.js");
    await read("not a script's name", text);
    await read("one that is not there", join(inside, "missing.js"));
    await read("one outside", outside);
    await read("a link that leaves", join(inside, "escapes.js"));
    await read("a link to another kind", join(inside, "renamed.js"));
    await read("a folder", join(inside, "folder.js"));
    await read("one nobody may read", closed);

    await t.call("children of a thread", "orchestration.getNativeChildWork", { threadId });
    await t.call("children of no thread", "orchestration.getNativeChildWork", { threadId: t.id("nobody") });
    await thread.close();
  },
};

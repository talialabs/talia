// A linked merge request that merges: the link carries the new state, and the
// thread settles by itself. One that the user takes back stays, whatever is
// read of the same merge again. GitLab, because its tool can be scripted.
import { execFileSync } from "node:child_process";
import { chmodSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { createProject, createThread, eventOf, SHELL, synchronized, watchThread } from "./shared/flows.mjs";

const REPOSITORY = "acme/group/app";
const url = (number) => `https://gitlab.com/${REPOSITORY}/-/merge_requests/${number}`;

const mergeRequest = (iid, over) => ({
  id: 100 + iid,
  iid,
  title: `Change ${iid}`,
  description: "",
  web_url: url(iid),
  author: { id: 2, username: "author-one", name: "Author One", avatar_url: null },
  source_branch: `feature/${iid}`,
  target_branch: "main",
  sha: "b".repeat(40),
  state: "opened",
  draft: false,
  has_conflicts: false,
  merge_status: "can_be_merged",
  detailed_merge_status: "mergeable",
  created_at: "2026-01-01T00:00:00.000Z",
  updated_at: "2026-01-02T00:00:00.000Z",
  merged_at: null,
  closed_at: null,
  labels: [],
  reviewers: [],
  assignees: [],
  source_project_id: 7,
  target_project_id: 7,
  project_id: 7,
  changes_count: "1",
  ...over,
});

/** A `glab` that is signed in and knows merge requests by their files. */
const GLAB = `#!/bin/sh
here=$(dirname "$0")
case "$*" in
  "auth status"*) printf 'gitlab.com\\n  ✓ Logged in to gitlab.com as octo (config.yml)\\n' >&2 ;;
  "api projects/acme%2Fgroup%2Fapp/merge_requests/4?"*) cat "$here/merge-request-4" ;;
  "api projects/acme%2Fgroup%2Fapp/merge_requests/5?"*) cat "$here/merge-request-5" ;;
  "api graphql"*) cat > /dev/null; echo '{"data":{}}' ;;
  *) echo "404 Not Found" >&2; exit 1 ;;
esac
`;

const synced = (number, state) => (item) => {
  const link = item.kind === "event" && item.event.type === "thread.pull-request-link-updated" && item.event.payload;
  return Boolean(link) && link.number === number && link.snapshot?.state === state;
};

export default {
  title: "a linked merge request merges and its thread settles",
  priority: 2,
  async run(t) {
    const git = ["remote", "add", "origin", `git@gitlab.com:${REPOSITORY}.git`];
    execFileSync("git", git, { cwd: t.project, env: { PATH: process.env.PATH, HOME: t.home } });
    const bin = join(t.home, "..", "bin");
    const says = (number, over = {}) =>
      writeFileSync(join(bin, `merge-request-${number}`), JSON.stringify(mergeRequest(number, over)));
    says(4);
    says(5);
    writeFileSync(join(bin, "glab"), GLAB);
    chmodSync(join(bin, "glab"), 0o755);

    await t.connect();
    // Only watched: which changes share one update is chance.
    const shell = await t.subscribe("shell", "orchestration.subscribeShell", SHELL, { recorded: false });
    await shell.waitFor(synchronized, "synchronized");
    const projectId = await createProject(t);
    await shell.waitFor((item) => JSON.stringify(item).includes('"provider":"gitlab"'), "the repository's forge");
    const link = (threadId, number) =>
      t.dispatch(`link !${number}`, {
        type: "thread.pull-request.link",
        commandId: t.id(`link-${number}`),
        threadId,
        host: "gitlab.com",
        repository: REPOSITORY,
        number,
        url: url(number),
        source: "manual",
      });
    const read = (number) =>
      t.call(`read !${number} again`, "pullRequests.invalidate", {
        reference: { provider: "gitlab", host: "gitlab.com", projectId, repository: REPOSITORY, number },
      });

    for (const [number, over] of [
      [4, { state: "merged", merged_at: "2099-01-01T00:00:00.000Z" }],
      [5, { state: "closed", closed_at: "2099-01-01T00:00:00.000Z" }],
    ]) {
      const threadId = await createThread(t, projectId, { name: `thread-${number}` });
      const thread = await watchThread(t, threadId, `thread ${number}`);
      await link(threadId, number);
      await thread.waitFor(synced(number, "open"), "the open merge request");
      says(number, over);
      await read(number);
      await thread.waitFor(synced(number, over.state), "its end");
      await thread.waitFor(eventOf("thread.settled"), "the thread to settle");
      await t.settle();
      await t.dispatch(`take thread ${number} back`, {
        type: "thread.unsettle",
        commandId: t.id(`unsettle-${number}`),
        threadId,
        reason: "user",
      });
      await read(number);
      await t.settle();
      await thread.close();
    }
    await shell.close();
  },
};

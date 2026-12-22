// A `glab` for the walk: a project on GitLab that takes one merge request.
import { chmodSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const MERGE = {
  remote: "git@gitlab.com:acme/group/app.git",
  branch: "walk-merge-request",
  number: 4,
  posted: "api --method POST projects/:fullpath/merge_requests",
};

const LISTED = [{
  iid: MERGE.number,
  title: "Parity title",
  web_url: "https://gitlab.com/acme/group/app/-/merge_requests/4",
  source_branch: MERGE.branch,
  target_branch: "main",
  state: "opened",
  updated_at: "2026-01-02T03:04:05.000Z",
  source_project_id: 7,
  target_project_id: 7,
}];
const PROJECT = { id: 7, path: "app", path_with_namespace: "acme/group/app", default_branch: "main" };

export function writeMergeGlab(bin, log) {
  const listed = join(bin, "glab-listed.json");
  const opened = join(bin, "glab-opened");
  writeFileSync(listed, JSON.stringify(LISTED));
  writeFileSync(
    join(bin, "glab"),
    `#!/bin/sh
echo "$*" >> '${log}'
case "$*" in
  "--version") echo "glab 1.55.0" ;;
  "mr list"*) if [ -f '${opened}' ]; then cat '${listed}'; else echo '[]'; fi ;;
  "mr view"*) cat '${listed}' | sed 's/^\\[//;s/\\]$//' ;;
  "api projects/:fullpath") echo '${JSON.stringify(PROJECT)}' ;;
  "api --method POST"*) cat > /dev/null; : > '${opened}'; echo '{}' ;;
  "api user") echo '{"username":"walker"}' ;;
  *) echo "404 Not Found (HTTP 404)" >&2; exit 1 ;;
esac
`,
  );
  chmodSync(join(bin, "glab"), 0o755);
}

/** The commands run, the one that opens cut after its path. */
export function mergeRuns(log) {
  if (!existsSync(log)) return [];
  return readFileSync(log, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => (line.startsWith(MERGE.posted) ? MERGE.posted : line));
}

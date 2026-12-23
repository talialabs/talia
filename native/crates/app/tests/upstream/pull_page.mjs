// Writes pull_page.json: the invented open pull request of the server's own tests, as GitHub
// answers the reads of its page. `node pull_page.mjs`.
import { writeFileSync } from "node:fs";
import { pull, repository } from "../../../../../crates/talia-pull-requests/tests/upstream/fixtures.mjs";

const core = pull();
const access = {
  id: "PR_7",
  number: 7,
  state: "OPEN",
  headRefOid: core.headRefOid,
  viewerCanUpdate: true,
  viewerDidAuthor: false,
  headRepository: { viewerPermission: "ADMIN" },
};
writeFileSync(
  new URL("pull_page.json", import.meta.url),
  `${JSON.stringify({
    core: { data: { repository: repository(core) } },
    access: { data: { repository: repository(access) } },
  })}\n`,
);

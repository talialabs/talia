// The issues of the GitHub that the browser step of the issues page talks to:
// `more` of the pull requests' `servePage`, answering by the name of the
// request whatever its variables. Everything is invented.

import { issue, row, searched } from "./fixtures.mjs";

export const ISSUES = {
  row: "Issue 7",
  body: "The body.",
  remark: "Comment IC_1",
  said: "A word from the walk",
};

const data = (value) => ({ data: { rateLimit: { cost: 1 }, ...value } });
const statuses = { planningStatuses: { nodes: [] } };
const read = issue(7, { status: null, viewerCanSetStatus: true });
const detail = data({ viewer: { login: "octo" }, repository: { viewerPermission: "WRITE", ...statuses, issue: read } });

export function issues(name) {
  switch (name) {
    case "IssueSearchWithStatus":
      return data(searched([row(7, { status: null }), row(8, { status: null })]));
    case "IssueViewer":
      return data({ viewer: { login: "octo" } });
    case "IssueDetailWithStatus":
      return detail;
    case "IssueNodeId":
      return data({ repository: { issue: { id: "I_7", state: "OPEN", stateReason: null } } });
    case "IssueStatuses":
      return data({ repository: { ...statuses, issue: { viewerCanSetStatus: true, status: null } } });
    case "IssueCandidates":
      return data({
        repository: {
          labels: { pageInfo: { hasNextPage: false }, nodes: [] },
          assignableUsers: { pageInfo: { hasNextPage: false }, nodes: [] },
        },
      });
    case "IssueTemplates":
      return data({ repository: { templateDirectory: null, issueTemplates: [] } });
    case "POST /repos/Acme/App/issues/7/comments":
    case "PATCH /repos/Acme/App/issues/7":
      return {};
    default:
      return undefined;
  }
}

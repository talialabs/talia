# talia-issues

Issues on GitHub and the threads that work on them.

## What exists

- All twelve `issues.*` methods of the web app, and the commands `thread.issue.link` and
  `thread.issue.unlink`. `issues.summaries` answers that GitHub has no such read, as upstream does.
- The tracker is behind `IssueTracker` (`tracker.rs`); `service.rs` picks it by the project's
  repository (and a fork's parent on the same server), reads several projects at once and keeps
  a detail for 30 s. GitHub's tracker goes through the pull requests' client, so it uses the same
  login, the same `gh` and the same budget.
- Announced capabilities: `issues`, `issueLinkedThreads`.

Proof: `tests/upstream/record.sh` runs upstream's service on invented replies and records what it
asked GitHub and answered, and what upstream's decider says to the link commands; `cargo test`
replays both. The walk has `the issues page`.

## Missing, against upstream

- Every other tracker. GitLab, Forgejo, Azure DevOps, GitCafe and TanStack Source have their own
  in their host's package; a project there is listed as one whose issues cannot be browsed yet.
  Linear and Jira, which need a token, come with `issueTrackers.*`.
- The agent's issue tools (`mcp/toolkits/issues`), and so the service calls only they make.
- Nothing refreshes a link's title after it is made. Upstream does not either.

## What surprised

- The project list carries no repository identity until something asks for it, so the service
  asks `ProjectShells::identity` for each project that has none.
- Upstream reads GitHub's replies strictly: one issue without a field it expects fails the whole
  listing of that project, not only that row.
- Linked threads are found by the link's own key, not by project: a thread of another project on
  the same repository is listed too.

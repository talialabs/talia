# talia-issues

Issues on GitHub, GitLab, Forgejo and Gitea, Azure DevOps, GitCafe, TanStack Source, Linear and
Jira, and the threads that work on them.

## What exists

- All twelve `issues.*` methods of the web app, and the commands `thread.issue.link` and
  `thread.issue.unlink`.
- `issues.summaries` reads up to 64 issues of one project at once, on GitLab and, unlike upstream,
  on GitHub (`github/summaries.rs`): one GraphQL request instead of a whole detail for each, so that
  the app can look at linked issues every minute. The app is told by the capability
  `gitHubIssueSummaries`, which upstream's contract does not have; the unmodified web app never asks.
  What was read of each issue on GitHub is held for 30 s, as a detail is, so that a second app on the
  server costs nothing (`service/together.rs`); a write, a `refresh` or a read of the whole issue
  forgets it.
- The tracker is behind `IssueTracker` (`tracker.rs`); `service.rs` picks it by the project's
  binding, then by its repository (and a fork's parent on the same server), reads several projects at
  once and keeps a detail for 30 s. GitHub's tracker goes through the pull requests' client, so it
  uses the same login, the same `gh` and the same budget.
- Linear and Jira, which need a key: `issueTrackers.list`, `.connect` (which also disconnects) and
  `.bindProject`, more than one account of each, and a project bound to teams or Jira projects.
  `standalone.rs` is what such a tracker must do.
- The keys: `secrets.rs` (where they are kept: `<state>/secrets`, one file each, mode 0600, written
  whole, as upstream keeps them) and `connections.rs` (when they are written and removed). No
  answer, error or log holds one; what a tracker echoes back is cut out. The other places that
  handle one are the header in `http.rs` and what each `api.rs` puts in it.
- GitLab, over `glab api` with `glab`'s own login (`gitlab/`; `cli.rs` runs the program). The
  login in `GITLAB_TOKEN` and its kin is the default host's: a project on another host runs `glab`
  with them emptied, as upstream does. What `glab` prints on failure only chooses the sentence shown
  and is neither kept nor logged.
- Forgejo and Gitea (`forgejo/`), over the accounts of their pull requests (`talia-pull-requests`'
  `ForgejoCli`: `gt`, or `fj`'s stored token), so no keys here either. It creates issues, comments,
  changes title, body, labels and assignees, closes, reopens and reacts.
- Azure DevOps work items (`azure/`), over `az` with `az`'s own login, so no keys here: the
  organization is named on every call and no checkout is asked (`--detect false`). A scope is
  `organization/project`, out of the remote's `organization/project/_git/repository`. A listing is a
  WIQL query paged by date and id; a request body goes through a temporary file and a text that
  starts with `@` through stdin, as `az` would otherwise read the file it names. Which states are
  closed is kept 10 minutes, and a refresh reads it anew. It creates work items, comments, changes
  title, description, tags and assignee, sets a state and reacts to comments.
- GitCafe and TanStack Source (`hosted/`), over their REST APIs with a bearer token. GitCafe's
  issues are read only (list, detail with every comment); TanStack Source's are also created,
  commented on, edited, labelled, assigned, closed and reopened. Both are what upstream allows.
  `login.rs` finds the token as upstream does: one saved in Settings (a secret reference is read
  through `SecretReader`), else `CAFE_TOKEN` or `SRC_TOKEN` for the host its CLI would send it to,
  else `cafe auth http credential ... get` or `src auth token`; kept for 5 minutes, dropped when
  the host refuses it. `api.rs` sends it to the forge's own hosts only, follows a redirect only
  within the same API, and cuts it out of what the host says. Those two files are all that
  handle it, besides the header in `http.rs`. The `User-Agent` is `talia`.
  Unlike upstream:
  - A moved issue is still read (the host's redirect is followed), but the answer keeps the key
    and address that were asked for, never the new number under the old repository; a write with
    that answer goes to the asked number, and the host sends it on or refuses it. Its linked pull
    requests are listed under the asked repository, as upstream lists them.
  - `cafe` is run with `CAFE_TOKEN` empty: it would hand that token out for either host.
  - The token is cut out of a host's words before they are shortened.
  - An issue filed whose labels or assignees then fail is named in the error.
  - All who wait for a login get the same answer, a failure too.
- Announced capabilities: `issues`, `issueLinkedThreads`, `issueTrackerAccounts`.

Proof: `tests/upstream/record.sh` runs upstream's services on invented replies and records what they
asked GitHub, Linear and Jira and ran `glab` with and what they answered, and what upstream's decider says to the link
commands; `cargo test` replays all of it. The walk has `the issues page`, `the issues of GitLab` and
`the issue trackers` (Linear: a refused key, connect, bind, list, open, comment, disconnect).
Forgejo is replayed through a scripted `gt` (`upstream/forgejo.mjs`) and Azure DevOps through a
scripted `az` (`upstream/azure.mjs`); Azure has no walk step, and upstream's scenario
`issues-refresh-reads-new-azure-state` drives the Azure list. The walk's `the issues of Forgejo`
runs a scripted `gt` (`upstream/page-forgejo.mjs`): list, open, comment. GitCafe and TanStack
Source are replayed with a made-up network and CLIs (`upstream/hosted.mjs`, also what the agents'
tools ask; answers, each request with its token and each CLI run are compared); the walk's `the issues of GitCafe and TanStack Source` sends the server through a
proxy that stands for both hosts (`upstream/page-hosted.mjs`): list and open on both, comment and
close on TanStack Source. Neither was tried against the real host.

`service/agent.rs` is what only the agents' tools ask (`projectScope`, `resolveUrl`, `linkMetadata`),
offered with the `issues.*` calls as `talia_kernel::IssueActions`. A link reads the title alone
where the tracker can (`IssueTracker::link`, GitHub). `tests/upstream/agent.mjs` and
`issue_urls.mjs` record upstream's answers.

## Missing, against upstream

- TanStack Source's sign-in with a code in Settings is not used for issues; upstream's issue
  tracker does not use it either.
- For the agents' tools: resolving a Linear or Jira URL follows `resolveUrl` but is not replayed
  against upstream.
- Nothing refreshes a link's title after it is made. Upstream does not either.
- Jira has no walk step: it is only reached over https. The replay covers it.
- Markdown to Jira's format is parsed here with `pulldown-cmark` and upstream with mdast. The
  recorded cases agree; a corner that is not in them may not.

## What surprised

- The project list carries no repository identity until something asks for it, so the service
  asks `ProjectShells::identity` for each project that has none.
- Upstream reads GitHub's replies strictly: one issue without a field it expects fails the whole
  listing of that project, not only that row.
- Linked threads are found by the link's own key, not by project: a thread of another project on
  the same repository is listed too.
- A refused connect carries the tracker's own error as `cause`; an issue error carries none.
- The order of `nextCursors` follows which project answered first, upstream too.
- Of the reads a detail makes side by side, how many have started when one fails differs run to
  run; the replay allows it.
- An import of a home keeps which project is bound to what and the list of added accounts, but no
  key: the import says which sign-ins to repeat. Until then an added account shows as not
  connected.

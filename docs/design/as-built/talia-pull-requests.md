# talia-pull-requests

Pull requests on GitHub: the login, the reads and writes, and which thread they belong to. On
GitLab there are a checkout's merge requests and pages that read and act; on Forgejo and Gitea a
checkout's pull requests and pages that read and act; on Bitbucket a checkout's pull
requests and pages that read and write; on Azure DevOps the reads, opening one and acting on it.

## What exists

- All `pullRequests.*` methods of the web app. `POST /api/pull-requests/diff` is the diff.
- Review guides (`guides/`), below.
- Over `gh`'s `http_unix_socket` a request with a body is not sent on to another origin: the
  redirect is the answer, as upstream. Without the socket it follows, as `fetch` does.
- The page's parts: list, filter and mention names, detail, conversation and the rest of a
  thread, diff and the lines around a hunk, checks, hover preview, line counts by kind of file,
  files ticked as viewed, stacks, artifacts, merging and the other actions, comments, reviews,
  labels, reviewers, linked threads.
- What the server says on its own (`live.rs`, `scope.rs`): which reads to make again after a
  turn, a write and a manual refresh, with upstream's scope, so that a page reads only what
  changed; and a number when the threads linked to pull requests change.
- For a client of several servers: `routing`, `routingIdentity`, and the `expectedAccountId`
  guard on every method about one pull request.
- `dyn RepositoryCloner` for the projects' tracked clones (`clone.rs`): the lookup, git's
  progress lines read as upstream reads them (`tests/upstream/progress.mjs`), LFS downloads
  watched, the other protocol when one is turned away (`clone_url.rs`, upstream's
  `cloneUrlForProtocol`, held against `record.sh clone_url`; SSH after HTTPS for every host that
  is GitHub's), and cancel. What git echoes is redacted as upstream does (`record.sh redact`).
- `lookupRepository` on GitHub, GitLab (`glab`), Forgejo and Gitea (`fj`/`gt`), Bitbucket (the
  token of Settings or the environment) and Azure DevOps (`az`) (`hosted/`,
  `forgejo/repository.rs`), held against `record.sh lookup`. Also Cursor Origin (its API, with
  the token of `origin`; a name, a remote's address or a page on cursor.com), GitCafe and
  TanStack Source, each held against a stand-in. Unlike upstream, an Origin repository with a
  `%` in its name is refused (`record.sh publish_origin` holds the reading of the name). As upstream, a missing program or
  login is answered with its one fixed sentence; only "not found" and a bad name are said.
  Not held: a repository looked up with an `fj` account that works (upstream asks it over HTTPS
  only). `gt`'s `ssh_host` is not read, an SSH address of a `gt` server mounted below a path
  has to name the path. A saved Bitbucket
  token may name a secret. Not built: discovery does not ask Bitbucket's `/user`, so a token
  shows as `unknown`; a lookup does not heed the pages' pause after Bitbucket's 429; lookups are not held to four
  programs at once.
- A forge's program (`tool.rs`) leads its own process group, ended whole on timeout or
  cancel, with its output limited while it is read.
- Also here: `cloneRepository`, discovery, the pull request
  of a branch for thread status and settling, checking one out as a thread, link commands.
- `sourceControl.publishRepository` (`publish.rs`: the repository is made at GitHub, GitLab,
  GitCafe, Forgejo, Bitbucket, Azure DevOps, Cursor Origin or TanStack Source, added as a remote
  and pushed to, HTTPS tried after a refused SSH key),
  `publishHost`, `star` and `starred`
  (`account.rs`). `pingdotgg/t3code` always counts as starred, so the app never asks talia's
  users to star upstream.
- `dyn ForgeLogins` (`discovery/claim.rs`): which forge holds a login for a host that
  no forge's name claims, and where the pages of a Forgejo or Cursor Origin repository are.
  Compared with upstream's server by `record.sh claim`.
- Signing in to a GitHub App with a code (`github/app.rs`, `sign_in.rs`), on when
  `T3CODE_FEATURE_FLAGS` names `github_app_client_id`. The session is a secret kept through
  `SignInStore` (`talia-settings`), refreshed ahead of expiry, and ranks below a saved token and
  an owner rule, above the environment and `gh`. What the app may not reach is asked again with
  the user's own credential. `appAccess` says which repositories the installations cover.
- On a GitLab remote, over `glab` (`gitlab.rs`): the git menu opens a merge request and finds
  the open one (or opens a draft by its title), a branch's status names it, and a merge request
  is opened as a thread (its head is `refs/merge-requests/<n>/head`), a gitlab.com one from a
  checkout on another forge too. `GITLAB_TOKEN` is withheld when the checkout, the call or a
  pasted URL names another host or port.
- The pull request pages of a GitLab project (`gitlab_page.rs`): the list (carried on past one
  page), line counts, a merge request with what its reader may do, its conversation
  (`gitlab_talk.rs`: threads, reactions, commits) and its changes. Held against
  `record.sh gitlab` and `gitlab_act`. Another repository of a GitLab is read and acted on
  through any checkout on that host; with none on gitlab.com the answer is that a project is
  missing.
- What is done on a GitLab merge request (`gitlab_act.rs`): comment, reply, resolve, react,
  rewrite, review with line comments, merge and the other actions, labels and reviewers. Every
  write reads the permissions afresh, sends its body over standard input and is sent once. An
  id that goes into a path, and a repository `glab --repo` could read as an address, are
  refused. A job's log and running it again are `gitlab_jobs.rs`: the job is the
  `nativeId` of `gitlab_checks`, which a client is not sent, so a detail read keeps the checks
  with it beside its answer. A status of another system has neither.
  As upstream, a review that fails halfway keeps the lines already posted.
  Upstream gives `glab mr --repo` the bare path; here it is `https://<host>/<path>`. In glab's
  source (`internal/glrepo/repo.go`, `fromFullName` and `FromURL` on `main`, read 2026-12-23)
  a bare path of three parts or more is taken for `host/group/project` where the first part
  names a host glab knows, and a URL is read as its host and its whole path at any depth
  (less a configured subfolder). Not run: no `glab` is on this machine.
- The pull request pages of a Forgejo or Gitea project, over `gt` (`forgejo.rs`,
  `forgejo_page.rs`, `forgejo_checks.rs`): the list (carried on from page to page), a pull
  request with its statuses and the ones the branch requires, its conversation with reactions,
  its changes and its labels. Held against `record.sh forgejo`.
  What a person does there (`forgejo_act.rs`): comment and rewrite one, review with line
  comments, merge now or once checks pass, draft and ready (a WIP title), close, reopen, update
  the branch, title and body, reviewers, reactions, labels. Held against `record.sh forgejo_act`.
  Unlike upstream: a write the server did not clearly turn down (no answer, 5xx) says it may
  have been done, a merge is looked up then and counts only at the head the person saw, and a
  comment id that is not a number is refused. A `runAction` answers no summary, so the client
  reads again. Not seen against a real Forgejo, `gt` or `fj`.
  Kept as upstream has it: without `expectedHeadSha` a merge sends no head. Whether Forgejo checks
  `head_commit_id` for a scheduled merge, or drops the schedule at a later push, is not known.
  Starting a thread in a checkout with no `origin` and a first remote on an unknown host can fetch
  another repository's head (local only). The test of `prepare.rs` covers
  `git.resolvePullRequest` only. A hover is answered as the others are (`preview`). A branch's
  pull request is looked for through the whole list: where the server ignores `head` it is read
  once and then only what is newer, for an hour, as upstream does (tested against a server of our
  own, not recorded from upstream).
- On a Forgejo remote, over `gt` (`forgejo_branch.rs`): the git menu and `pull_request_create`
  open a pull request (a draft by its `WIP:` title) and find the open one, a branch's status
  names it, and one is opened as a thread (`gt pr checkout`, or its `refs/pull/<n>/head`). An address of another
  repository is refused; upstream reads that number in the checkout's own.
- The pull request pages of a Bitbucket project (`bitbucket.rs`, `bitbucket_page.rs`): the list (searched and filtered by Bitbucket, carried on from page to page), a pull
  request with its statuses, line counts and conflicts, its conversation and commits, its
  changes and one commit's, its checks alone. Upstream counts no lines by kind of file there
  (`changeBreakdown` is null). The token is Settings' or `T3CODE_BITBUCKET_*`; it goes to the API's
  origin and no other, and a redirect or next page that names another is refused.
  `bitbucket.org` is read without a checkout of the repository. As upstream,
  `T3CODE_BITBUCKET_API_BASE_URL` points all of it elsewhere. The hover preview is read from the
  held detail or from the pull request alone.
- A check's log and running its pipeline again, for the agents' tools (`bitbucket_logs.rs`). A
  re-run is one POST; a pipeline with variables is refused, as upstream. A finished log is
  followed to the server that stores it, without the token (`Bitbucket::log`).
- After a 429 from Bitbucket, reads that nobody waits for are not asked until the time it named,
  or 30 s and doubling (`bitbucket.rs`, the same memory as GitHub's, `github/limits.rs`). The
  detail, conversation and checks of an open page, and every change, still go out.
- Writing to them (`bitbucket_write.rs`, below).
- On a Bitbucket remote (`branch/bitbucket.rs`): the git menu opens a pull request against the
  repository's development branch, or its main one (a draft is opened as a plain one, as
  upstream), and links it to the thread; a branch's status names its pull request, and
  one is opened as a thread by number or address (git fetches the branch, a fork's from a remote
  added for it into `t3code/pr-<n>/<branch>`, upstream's name). Both are held against
  `record.sh bitbucket`, the pages and the writes too.
- The pull request pages of an Azure DevOps project, over `az` (`azure.rs`, `azure_json.rs`,
  `azure_page.rs`): the list (paged by `--skip`), a pull request with its
  reviewers, labels and branch policies as checks, its conversation and commits, its changes,
  and both sides of a file. `az` gives no patch: the changed files are fetched as one zip
  (`devops invoke ... blobs`) and compared here (`azure_diff.rs`, jsdiff's algorithm).
- What an Azure DevOps page changes (`azure_act.rs`): merge (or squash), ready and draft,
  abandon and reactivate, auto-complete on and off, the title and description, and reviewers
  asked and no longer asked. A reviewer named `@...` is refused, which upstream lets `az` read
  as a file.
- On an Azure DevOps remote (`branch/azure.rs`): a branch's status names its pull request, one
  is opened as a thread by number or address (a fork's is refused, as upstream does), and the
  git menu opens one, a draft too, with the repository's template. Held, with the pages,
  against `record.sh azure`; `az` is a script and `ssh` another.
- The pull request pages of a Cursor Origin project (`origin.rs`, `origin_json.rs`,
  `origin_page.rs`): the list (carried on from page to page), a pull request with its checks and
  whether it merges, its conversation, reviews and commits, its changes and one commit's, the
  hover preview, the linked ones. A person can comment, answer a thread and resolve it,
  merge (merge commit or squash), close, reopen, return to a draft and mark ready, review with
  comments on lines, and rewrite the title, the description and a comment (`origin_write.rs`),
  each one request. A change that names a head, a merge, a reopening and "ready" read the pull
  request afresh first. Origin merges the open ones below a pull request with it, so an open one
  directly below is refused, as upstream (one further down behind a closed one is not looked for). On an Origin remote (`branch/origin.rs`) a branch's status
  names its pull request, the git menu opens one, and one is opened as a thread by number or
  address (`origin pr checkout`). Held against `record.sh origin`. Origin has no search,
  labels, reviewers, reactions, check logs, files ticked as viewed or lines around a hunk, for
  upstream too. The token of `origin auth token` is held five minutes (as upstream) and goes to
  `https://api.cursor.com` in a header alone; no redirect and no address out of an answer is
  followed. After a 401, by which nothing was done, the token is read afresh and the request sent
  once more; no other failure of a change is sent again. After a 429 what nobody waits for pauses. Its pages are at `cursor.com/codebase`, its git host is
  `origin.cursor.com`; links and remotes are known by the second.
- A server `fj` is signed in to is asked over HTTP with `fj`'s stored token (`forgejo_fj.rs`,
  held for that server, never sent outside `/api/v1/`); every other server over `gt`. An HTTP(S)
  remote means the server of its exact host and port, and is sent plain only when it is plain; the
  SSH names of the key file and a match without the port are for SSH remotes, for `gt` too. A page
  names a host, so the checkout's remotes say which of the two it is. `fj` is run first to renew the token, and its checkout is git's
  own fetch of `refs/pull/<n>/head` into `pulls/<n>`, which leaves an existing branch alone.
- Files ticked as viewed on GitLab, Bitbucket, Forgejo, Gitea and Azure DevOps (`viewed_here.rs`), which
  keep no ticks of their own: this server does, in `pull_request_files_viewed`, by the account
  signed in and the blob each file had. A file whose blob changed reads `dismissed`. The head's
  blobs are held for a minute, without upstream's serving of an older answer while it reads
  again. Held on each host against its script of `tests/upstream`. GitLab is asked for the blobs
  of the ticked paths alone.
- One open page costs GitHub what upstream's does, request for request (counted in the walk on
  the same fake): 8 to open (core, file counts, two run lists, conversation, review threads,
  commit counts, stack), 2 more for the Code tab (diff, viewed files), then 3 about every 38 s
  while checks are unfinished (core and the two run lists, those with their `etag`). The list
  beside it asks 3 searches every 5 minutes.
- A list costs one search, and one more for each repository it has no row for: GitHub's search
  says nothing of a repository it does not index, so the list asks whether it knows this one.
  Four are asked at a time, beside the question about mergeability; lists read at once share the
  question; the answer holds for an hour and for one login, also after a write, a push or
  "Refresh". So a repository renamed on GitHub can look empty for up to an hour, as in upstream.

Proof: `tests/upstream/record.sh` runs upstream's service on invented replies and records what
it asked GitHub and answered; `cargo test` replays that against a fake GitHub. The walk has
`the pull requests page`, `the parts of a pull request page` and `a stack of pull requests rebased`,
in both looks.

`check_logs.rs` reads the logs of failed checks and re-runs them (`checkLogs`, `rerunChecks`), and `merge_message.rs` takes coding agents' credits out of a merge commit's message (`removeAgentCredits`, compared with upstream's own on `tests/upstream/expected/merge_message.json`). Only the agents' tools and the web app's `runAction` reach them.

`stack.rs` puts a pull request into a native GitHub stack (`linkStack`) and merges, arms or
disarms one as a whole (`runAction` with `stackNumber`). Layers that have landed are left out,
the others must have the heads the caller named, and GitHub gets one request for all of them.
More careful than upstream: two open pull requests of the branch below stop the linking; a
merge that was sent and fails in any way but GitHub's own refusal says that it may still be
running; writes and `linkStack` run in a task of their own, so that a caller who gives up does
not leave readers with what was held before.

## Linked pull requests and issues (`link_subjects.rs`)

`LinkReader` is the kernel's `LinkSubjects`, upstream's `resolveLink`: of an address out of a message, a pull request or issue of github.com (one `GET repos/o/r/issues/n` under the repository's login) or gitlab.com (`glab api`, the environment's token kept from another host). No other host is asked. `tests/upstream/link-subjects.mjs` records upstream's providers.

## Pictures and films (`media.rs`, `media/`)

`gitHubMediaFetch.ts` and `gitLabMediaFetch.ts`, behind `talia_kernel::HostMedia`.
GitHub's login goes only to
`https` addresses of `github.com` and its `www`, `raw` and `media` hosts, without
a port; a redirect is followed by hand, at most three times, and each hop is
decided for itself. A private attachment is asked for through GitHub's markdown
renderer, a file kept by Git LFS from `media.githubusercontent.com/media/…`. A
host has ten seconds to connect, five minutes to begin its answer and as long
between two pieces of it; the whole has no limit. Proof:
`tests/upstream/media.mjs` records upstream's requests and `media_tests.rs`
compares talia's, the `authorization` header included.

A GitLab upload (`/uploads/<secret>/<name>` below a project) is read through the
API with the token `glab` stores for its host (`media/glab.rs`), and at its own
address without one where that fails. The token goes to the upload's origin and
to no other; only a host `glab` is signed in to, or gitlab.com, is asked at all;
`glab` runs with the token variables of the environment emptied, and its top
level token is not taken for a host it does not know: a `glab` that was killed,
timed out or is not there is no answer, and unlike upstream, one that exits
non-zero when asked for the top level token proves nothing, so only a host
`glab` lists gets a token then. Each host is asked about in a task of its own
(at most four at once), so a cached token waits for nobody and a client that
leaves does not kill a `glab` that may be refreshing a login. Proof:
`tests/upstream/media-gitlab.mjs` and `media/gitlab_tests.rs`, the `glab` there
a script.

Left as upstream has them:

- An escaped `/` in an upload's name reaches the API path, which a proxy that decodes it could resolve elsewhere.
- Only `image/svg+xml` gets the policy against scripts, not every `+xml` picture type (`talia-web`).
- The token and the API path are at the origin's root, also for a GitLab in a subfolder.
- A redirect may lead to any `https` address, private ones too (without the token), and an answer has no size limit.

**Not tried against GitHub or GitLab itself.**

## Review guides (`guides/`)

`reviewGuide` and `generateReviewGuide`; the page asks every few seconds while one is written, nothing is pushed. One run per pull request and head commit, held in memory; a finished guide is in `pull_request_review_guides`. A run reads the pull request, fetches its head into a private ref, checks it out in a scratch worktree (0700) and has Claude or Codex read it (`talia-launch` chooses which and limits it). `shape.rs` cuts the answer to upstream's limits. The worktree and the refs are removed however the run ends; a stopping server ends the git call in hand and cleans up before it goes.

Proof: `tests/upstream/guide.mjs` (the prompt and the shaping) and `guide_service.mjs` (upstream's service over the same commits), and `investigations` in `talia-launch/tests/title.json` (how Claude is started and what it may not do). To review: what deletes is `guides/checkout.rs`, what gives access is `talia-launch/src/title/claude.rs`.

Missing: a provider that is still being installed is not waited for (upstream's installation gate). Codex reads it in its `read-only` sandbox with upstream's time limit, which no test holds against upstream, and no real agent has written a guide.

## What the redesigned web app reads

On GitHub only, as upstream's redesign (`docs/upstream/redesign-delta.md`): a check's `startedAt` and
`completedAt`, a review thread's `snippet`, a commit's `checks`, the conversation's `reviewRequests`,
and a reviewer candidate's `suggestion` and `requestedAt`. Their questions and answers are recorded
from the merged tree, not the pin (`record.sh`, `$TALIA_REDESIGN`). Not copied: the redesign's retry
of a shared lookup whose first reader gave up.

## Held answers

- `observedAt` is the time before the host was asked (upstream's `observeRead`), so a slow answer
  is not taken for newer than what was read after it was asked for. An answer that is held or
  shared keeps the time of its own read, and one put together from several the oldest of them.
- Every read of a repository asks as the login that Settings choose for it
  (`Repository::context`; upstream's `withRepositoryAccount`). A listing is read by account:
  a viewer, a search and a request for counts for each login, a host usable when one of its
  accounts is. As upstream, these stay on the host's own login: a pull request's artifacts,
  the star, the app's access, discovery, whose name a bare repository to clone is under, and all
  of talia-issues. Proof: `tests/it/logins.rs` against `record.sh logins`, and every recorded read
  in `against_recording` looks at who asked. Two differences: the number of a repository
  (`branch/ids.rs`) is asked as the repository's login, upstream asks as the host's; and a project
  that could not be read does not name the account that was used (upstream's `accessHint`).
- Every answer is held under the login that read it, named by the token's fingerprint as
  upstream's `credentialScope` is: pages, listings, line counts, the viewer, summaries. A routed
  read names the login it is kept to. A change of the source control accounts in Settings drops
  everything and publishes an `invalidate` refresh. The pull request of a branch (a thread's
  status) is held per checkout, as upstream's is, and is dropped then too, which upstream does
  not do: there it lasts its one or five minutes. A token `gh` changes on its own is seen when
  the five minutes its token is held are over, as upstream's is.
- Without `allowStale: false` an earlier detail is given at once and a new one read behind it,
  under the same login; its state is told to the sync of linked pull requests like any read's.
  A patch of the last ten minutes is given the same way. The agents' tools, the watch and the
  workflows are never given an earlier detail, and neither is the check of which files a diff
  lists.
- A diff that names no commit is held under the `updatedAt` the newest detail or summary gave
  (`readings.rs`, upstream's `lastGoodSummary`; lists give none, as upstream's do not), so once
  one of them has seen a push the earlier patch is not given. Which files a diff lists is held a
  minute whatever was seen, as upstream holds it. On Azure DevOps `updatedAt` is the creation or
  closing time, so a push shows only when the patch's minute is over (upstream too).
- Summaries and stacks outlive a restart for a minute, a file each in `caches/pull-requests/`
  of the state (0700, files 0600), named by a hash of what was asked, the login among it.
  Upstream keeps the same there; there is no table.
- A manual refresh of one pull request forgets that one's answers, for every project.

`record.sh answers` records upstream's service through a switch of account, a change of the
settings, old answers, a restart and a refresh of one; `answers.rs` replays it request for
request. Its settings step is played on `Listing`: that the server notices the change is not
tested.

## Rebasing a stack

`rebase.rs` is `githubStackRebase.ts`: every open layer is rebased onto the one below it in a
repository made for it, and pushed with a lease on the head the caller read. A person's checkouts,
their local branches and their uncommitted changes are never touched. It stops at the first layer
that fails. `it::rebase` builds the repositories of `upstream/rebase-cases.json` and compares each
branch, commit for commit, with what upstream's rebase left of the same ones (`upstream/rebase.mjs`);
it also stops the rebase halfway, races a push and loses a push's answer. The walk's `a stack of
pull requests rebased` presses the button.

Unlike upstream:

- No hook runs in that repository (a relative `core.hooksPath` of the person's configuration would
  take hooks from the branch that is checked out). Those the configuration defines are listed after
  `remote add`, since some may hold for that remote alone (`includeIf "hasconfig:…"`).
- Only `fetch`, `push` and `ls-remote` are given the token, and they run in `.git`, away from the
  branch's files (with `GIT_DIR`, because the driver sets `safe.bareRepository`). A merge driver
  that the configuration names by a relative path still runs the branch's file, without the token.
- `insteadOf` and `pushInsteadOf` of the configuration are switched off by a rule for the whole
  address. When `git remote get-url` still gives another one (`remote.origin.pushurl`,
  `remote.origin.url`, a rule as long) nothing is fetched. The tests and the walk therefore put a
  `git` in front of the real one that goes to a folder instead.
- A layer whose head is a fork's, or whose branch is the default one or the stack's base, is refused
  before anything is fetched.
- The checks and the push are one login's (`kept_credential`, `keeping`): the one Settings choose
  for the repository, and the app's sign-in only where it reaches it.
- Before a layer is pushed, the rebased tree is compared with a three-way merge of the same
  (`keeps_everything`), and a difference stops the rebase there. `git rebase` drops what was changed
  in a merge commit, and each commit whose patch the layer below has, also one that makes a change
  again after it was taken back; upstream pushes the result. The base of that merge is where the
  layer left the old one below it, not that one's head: "a lower layer that got more commits" would
  be refused. When the merge conflicts, or Git is older than 2.40, it stops only when a merge commit
  has changes of its own or more commits are dropped than the layer below has of them.
- After upstream's words the message names the branches that moved ("Pushed: #1."), or says that none
  did: upstream counts the layers, also those that needed no push.
- After a push that failed the branch is looked up. When it arrived all the same the rebase goes on;
  otherwise the message says that someone else changed the branch, or, unless the remote refused the
  push, that nobody can tell (it may still land), and then not that no branch moved.

A rebase that the server stopped in leaves the layers below moved and the others as they were. Asked
again it goes on, or stops at the layer that would lose a commit now; that one is for the person to
rebase. The clone is readable to its user alone. One that a killed server left is removed when the
next rebase begins, an hour after it was last used. Not seen against GitHub itself.

## Writing to Bitbucket (`bitbucket_write.rs`)

As `BitbucketPullRequestApi.ts` has it: merge (merge commit, squash, fast-forward) and decline;
comment, approve, ask for changes, comments on lines, replies, resolving; reviewers; a title, a
description and one's own comments. `capabilities`, `viewerPermissions` and the list's `actions`
say what upstream says.

What changes something there, each one request: `POST pullrequests`, `.../comments`,
`comments/{id}/resolve`, `approve`, `request-changes`, `merge`, `decline`; `PUT pullrequests/{n}`
(title, description, reviewers) and `comments/{id}`; `DELETE comments/{id}/resolve`.

- A write (`Bitbucket::send`) goes to the API's own origin with the token, follows no redirect
  and is not tried again. Unlike upstream, which follows one of the same origin up to three
  times. The HTTP pool sends a request again only when none of it was written.
- The git menu looks for an open pull request first and holds the checkout while it opens one.
- A review is several requests (line comments, the summary, then the verdict) and stops at the
  first that fails; asked again, the comments already there are posted again, as upstream.
- The reviewers are read and then replaced whole, so of two changes at once one is lost, as
  upstream. Upstream also gives up after 30 s, so a write that took longer may have happened.
- A `204` is success. Upstream answers "Bitbucket returned HTTP 204." to a thread it has just
  reopened.

Proof: `it::bitbucket` compares the requests and answers with upstream's and counts what
arrives after a redirect or an error. The walk's `a pull request on Bitbucket` comments,
approves, ticks a file and merges. All of it against a server of our own, never Bitbucket itself.

## Missing, against `PullRequestService.ts`

- A push from the git menu sends no `turn-pushed` refresh (a turn's end does send one).
- A summary is not answered from a detail read a moment before (upstream's `lastGoodSummary`
  is fed by both), so it asks GitHub once more. A merged pull request's conversation is held a
  minute, where upstream holds it ten.
- GitLab, Forgejo and Gitea have one login a host: their answers name none.
- No Enterprise variant of the core query.
- Approving workflows says only that the waiting ones could not be determined, where upstream's
  errors name why (more than one pull request with the head, a list too long).
- GitLab pages read neither a file GitLab withholds nor instances too old for `/diffs`.
  Nothing done on one has run against a GitLab: a script plays `glab`.
- Forgejo rows have no counts from `listStats` (upstream reads none either), and `gt` is asked who
  is signed in before each read.
- `fj`: a server mounted under a path is not found. Upstream resolves an SSH remote's web
  address from the account (`webUrl`); here such a project's host has no port, so a pull request
  link that has one is not taken for the project's. `gt`'s `ssh_host` setting is not read.
- A list does not fill the hover previews of its rows, as upstream's does; a preview is read
  when asked (Azure DevOps's too, unless it says otherwise above).
- On Bitbucket: before a merge or a decline that names a head, only the pull request is read,
  where upstream reads its whole detail. A review guide of a pull request from a fork finds no
  head (Bitbucket names it with a short hash and keeps no ref for it, for upstream too).
- Azure DevOps has no comment, vote, review thread or label change (as upstream). Reviewers are
  not offered to choose from (as upstream). After an action the answer carries no summary; the
  client reads again. A watch on one of its pull requests is not tested, nor is a thread in its
  own worktree. Never run against Azure DevOps or the Azure CLI itself.
- Cursor Origin, otherwise than upstream on purpose, from Origin's public API reference (read
  2026-12-23, not tried):
  - a merge always sends `expectedHeadSha`, the head just read, so a push in between merges nothing
    (409), and one whose head is not known is refused;
  - a merge without a chosen method sends none (upstream: `merge`), and Origin takes one that the
    repository allows;
  - a review of a named head sends that version's `versionNumber`, so verdict and lines stay on what
    was read; while Origin's head and version differ it is refused, and without a version number in
    the answer it goes out as upstream's;
  - reopening a closed draft leaves it a draft (`draft: true`); upstream publishes it;
  - reopening what is not closed and "ready" on a closed one are refused; Origin would publish the
    draft or open the pull request;
  - a comment on several lines keeps its first line; from one side to the other it is refused
    (upstream comments on the last line alone).
- Upstream reads some answers of Origin ahead of being asked, talia does not. A change that got no
  clear answer says that it may have been made, and one whose answer cannot be read counts as made (upstream: failed).
  Never run against Origin or the program `origin`.
- Publishing to GitLab pins every `glab` call to one host: the one the dialog named
  (`publishHost`, `Glab::publish_host`). New project, on the web and on mobile, names none; then
  it is that host only if it is also the host of the account discovery reports, which was shown
  as the owner, and nothing is made otherwise. Upstream lets `glab` pick then. Also unlike
  upstream: a configured host that is a URL is read as its host (upstream names none), a group
  whose `full_path` is not the one asked is refused (a name of digits is read as an id), and a
  request to make the project that got no clear answer says it may be there. The address pushed
  to is the one GitLab answers with, as upstream. `tests/upstream/publish_gitlab.mjs` records
  upstream's host and calls. Not seen against a GitLab or a real `glab`.
- Publishing to Forgejo and Bitbucket asks what upstream asks (`publish_forgejo.mjs`,
  `publish_bitbucket.mjs`). Which Forgejo server discovery shows and publishing asks is chosen
  as upstream chooses it, from one piece of code (`discovery/forgejo.rs`, `choose_forgejo.mjs`):
  `fj`'s default login before `gt`, and gt's `default_host` between several `gt` servers. The
  client shows discovery's host when there is one. Unlike upstream: a name alone is not sent to a
  server other than the one shown, and with none shown only where there is no other it could be
  (upstream sends it to gt's default when `gt` is too slow to verify several); a write without a
  clear answer (no answer, a 5xx or 408, a reply that cannot be read) says the repository may have
  been made. Never run against a Forgejo, a Gitea or Bitbucket. `fj`'s server is asked over
  HTTPS when publishing, which no test here speaks, so a publish through `fj` is not tested past
  the choice of server.
- Discovery names a Bitbucket token after the account `/user` answers with
  (`probe_bitbucket.mjs`), so the publish dialog does not offer an email address as a workspace.
- Publishing to Azure DevOps is `az repos create` as upstream runs it (`hosted/azure.rs`,
  `publish_azure.mjs`), with the sign-in `az` holds; talia sees no token. The organization is that
  of a full URL, else of the checkout's Azure remote (`origin` first), else the default of
  `az devops configure`; the project is the part before the name, else the remote's or the default
  one. `az` takes no visibility: the project decides who sees the repository, so "private" in a
  public project would be public. Unlike upstream, which pushes there and says nothing: when "private"
  is asked and the answer calls the project public, the repository is made, nothing is pushed and
  the answer says so and how to add the remote. Whether a real `az` prints `project.visibility` is
  not known; without it the push goes ahead. The remote's address is the one `az` answers with, not
  checked. New project does not offer Azure (upstream's client). Also unlike upstream: `organization/project/name` and a URL that is not a
  repository of Azure are refused (upstream reads the last two parts, drops the organization and
  can put the password of such a URL into an argument); where `az` knows no organization or
  project the answer says what to enter; a failure that is no clear refusal says that the
  repository may be there. Which failures are clear is read off the words of the Azure DevOps
  extension's source, never seen from a real `az`.
- Publishing to Cursor Origin (`hosted/origin.rs`, `publish_origin.mjs`) needs the program
  `origin` and its own sign-in (`origin auth login`), and nothing of the Cursor agent. The token
  that `origin auth token` prints goes into the header of requests to `https://api.cursor.com`
  and nowhere else; it is read once an operation (upstream keeps it five minutes). The repository
  is made and then made private, asked up to three times; when that fails nothing is pushed and
  the answer says that the team can see it. An answer whose `visibility` is not `private` is a
  failed try (upstream does not look), and making it and making it private go on when the client
  leaves (upstream stops). The remote's address is the one Origin answers with, not checked. An
  owner or a name of `.` or `..` is refused, which upstream sends to another address of the API,
  and an unclear answer says that the repository may be there. Discovery names the account by its namespace. Unlike
  upstream the reader gets the words of a refusal that they can do something about, and a refused
  push does not speak of SSH keys, which Origin does not have. Never run against Origin.
- When the repository was made and the remote cannot be added, the answer says so and where, for
  every forge. Upstream says only that the operation could not be completed.
- A read that reuses an `etag` under the app's sign-in is not asked again with the user's own
  credential when refused.

## Keeping links current (`sync/`)

`sync/reactor.rs` is `PullRequestSyncReactor.ts`: it reads the linked pull requests of every thread that is neither deleted, archived nor settled and writes what changed with `thread.pull-request-link.sync`, from which settling follows. Each minute; ones untouched for half an hour every 5 minutes; ones whose links lack a stack every 15; one closed for a day or merged no more. A failed read waits 1, 2, 4, 8, then 15 minutes, a rate limit pauses that host of that project until its time, and one the host does not know is not asked for again until someone asks. One pull request is one read however many threads link it, and a stack brings its layers along (`source: "stack"`).

Read at once: a link that was never read, an unmerged link when a merge or close command of the agent's ends, again when that run ends, and once when the thread settles; what the page, the agent's tools or another device's page saw in a new state (`sync/notices.rs`, upstream's two `subscribeStateChanges`).

When a shell command of the agent ends (`sync/shell.rs`, read as upstream's scanner reads it: quotes, comments, heredocs, Codex's `sh -lc`): a pull request that `gh pr create`, `glab mr create` or `src pr create` printed is linked (`source: "created"`, one command id per command, so an unlinked one stays unlinked), and a push (`git push`, `gh stack push`, `cafe stack submit`, `jj git push`) clears what the thread's watches knew of the checks. `tests/upstream/commands.mjs` records what upstream sends for 143 inputs written by hand and 2,500 put together by a seeded generator; `it::commands` compares them.

GitHub is asked for up to 25 pull requests in one GraphQL request (`github/batch.rs`, upstream's request resolver): reads that start within 10 ms of each other under one login go together. The other hosts are asked one by one (`gitlab_summary`, `forgejo_summary`, `bitbucket_summary`, `azure_summary`).

Proof: `tests/upstream/sync.mjs` runs upstream's reactor over a scripted host, clock and threads; `it::sync` compares every read and command in 23 cases. `summary.mjs` records the batched requests, `gitlab.mjs` and `forgejo.mjs` their summaries. Scenario 69 merges and closes a linked merge request on both servers: the thread settles, and one taken back stays.

## The agent's GitHub login (`agent_env.rs`)

`AgentLogins` is the `ForgeEnvironment` of the kernel
(`gitHubAgentEnvironment.ts`): a session in a GitHub checkout gets `GH_TOKEN`
for the login that Settings choose for its repository or owner. Which
repository that is follows `GH_REPO`, else the remotes and `gh-resolved`, as
`gh` ranks them. Nothing is handed unless the credential comes from `gh` and is
the chosen login: not a saved token, not one of the environment, not the app's
sign-in, and only on github.com and GHE.com, because `gh` reads `GH_TOKEN`
nowhere else. `tests/upstream/agent_env.mjs` records upstream's answers.

The GitHub entry of the settings is read as upstream's decoder reads it
(`decoded_settings`): hosts, owners and repositories are trimmed and without
regard to case, the last of two that collide counts, and an empty login or name
drops everything saved for GitHub. When a login is chosen and not handed out,
the server's log says for which host and repository, and why.

Known limits, all of them as upstream has them:

- An agent other than Claude that is already loaded keeps the account it was
  started with. A new choice in Settings, or a new remote of the folder, counts
  for it only once its process has been let go. Claude starts a new process for
  its next turn.
- A Codex thread that was let go and is loaded again by going back to an
  earlier message, or by a sign-in to a tool server, has no `GH_TOKEN`: its
  commands then act as the login `gh` itself uses.
- GitHub Copilot takes `GH_TOKEN` as its own sign-in too. In a checkout with a
  chosen login, Copilot itself runs as that account, with that account's
  subscription.

## GitLab's pipelines (`gitlab_checks.rs`)

The head pipeline is one check a job, named `stage / job` (GraphQL); where the stages cannot be read whole it is one `Pipeline` check plus the pipelines its trigger jobs started (REST `bridges`, on the pipeline's project, a fork's own). `pullRequests.checks`, the page's `checks`, the list's `checksState` and the watch read these; the watch also has upstream's fingerprint (`covers_detail` spares the detail read while checks run). `check_rows` gives each build a `nativeId` (`<project>/<job>`) for reading its log and running it again, which `shown` removes before a client sees it. `tests/upstream/gitlab_checks.mjs` records upstream's answers and what it asked; `it::gitlab_checks` compares them byte for byte on the queries and runs a watch over the real reads. Not seen against a GitLab.

## Watching (`watch/`)

`watch/rules.rs` and `message.rs` are upstream's `pullRequestWatch.ts`: what is news and what the woken thread reads. `commands.rs` decides `thread.pull-request.watch`, `.watch.sync` and `.watch.checks-reopen`; `watcher.rs` is `PullRequestWatchReactor.ts`: every two minutes, at once for a new watch, and when a merge or close command of the thread's own ends. Between sweeps, running checks are looked at every 30 s on Forgejo and GitLab (on GitLab the fingerprint first, the checks alone only where it says nothing), and under the app's sign-in on github.com each watched pull request's change stream is followed (`github/events.rs`, upstream's `gitHubPullRequestEvents.ts`). A conversation longer than ten pages is read on by cursor, pass after pass. Watches are stored on the thread's links, so they survive a restart. `tests/upstream/watch_rules.mjs` records upstream's answers to its own rule tests and `watch::tests` compares them; `it::watch` runs the watcher with the real decisions.

Unlike upstream, a check the base branch requires and the head does not list counts as running
(GitHub lists a check only once its job exists). The names come from `required.rs`: rulesets and
branch protection, by name (a rule's app is not looked at), asked only where the detail's read
shows a rule to ask about, held ten minutes a login and branch. Where they cannot be read, and on
every other host, the listed checks decide as upstream. One that has not come 15 minutes after
nothing else runs is named once a head and watch; `checksAwaitedSince` then holds the millisecond before
1970, which no clock gives and which needs no new field on the wire. An older talia would read that as a clock only on a head with no checks.

Not as upstream:

- `glab`'s rate limit is not told from another failure, so it pauses nothing; upstream stops a GitLab's reads until it lifts.
- With a `gh` or saved token GitHub's news is up to two minutes late, as upstream's is: only the app's sign-in has the change stream. No real stream was followed; the tests play GitHub's part.
- A read that is in flight when the watch is stopped is refused when it is recorded, not ordered against the stop.
- The life of a watch is not logged.

## What surprised

- Acting reads more than once on purpose (`record.sh act`). Merge, auto-merge and "update
  branch" go on where GitHub has no `refs/pull/<n>/head` and fails only the comparison. Each
  waiting workflow is approved after a fresh read of the head and the runs. A layer merged
  without its stack follows the rules, every page of them, of the branch under the stack.
- The page asks for the detail and its checks at once, and upstream makes one read of it. Without
  the same coalescing (`Listing::flight`) every opened page cost a second core read and two more.
- Upstream's check of who may see another file's lines is the diff itself: a path that the diff
  (or the commit) does not list is refused, so reading a diff records its paths.
- A refresh for a pull request of another repository still names every project on the asking
  project's own repository.
- After a manual refresh of everything upstream forgets which project is on which repository and
  sends unscoped turn refreshes until the next listing; talia always knows and scopes them.

When the lookup of a branch's pull request fails, storage clean-up shows why in upstream's words for GitHub and GitLab (`branch/words.rs`, `BranchPullRequest::failure`); for Forgejo, Bitbucket, Azure DevOps and Cursor Origin it says only that the pull request could not be read, since their words were not compared.

## The list over several hosts

The hosts are asked side by side, GitHub among them: one that hangs holds up the asking of no
other, and the answer takes as long as the slowest. Each keeps its own error.

## A pull request of a repository no project has

As upstream's `requireProject`, any checkout on the same host reads and answers it (GitLab,
Bitbucket, Forgejo, GitCafe, Cursor Origin, TanStack Source). Azure DevOps needs a checkout of
that repository, as upstream. With no checkout on the host at all, the public hosts
bitbucket.org, codeberg.org and source.tanstack.com are read through the selected project
(`readsPublicHostWithoutCheckout`), with the account signed in there.

## GitCafe and TanStack Source: login and requests

`src/hosted/{login,api,http,cli,token,forge}.rs`, shared with talia-issues: `Logins` finds the token,
`Api::request` sends it to the forge's own hosts only. `ApiError` carries the reason.

## GitCafe's pages (`gitcafe.rs`, `gitcafe_json.rs`, `gitcafe_page.rs`, `gitcafe_write.rs`,
`gitcafe_edit.rs`, `gitcafe_people.rs`)

Exists: the list with its filters and pages, preview, summary, detail with checks, the stack, the
conversation, the diff (whole; a commit's is refused as upstream refuses it), file contents, linked
pull requests' refresh and the agents' read tools, and comment, reply to a thread, resolve.
Expectations: `tests/upstream/gitcafe.mjs`, checked by `tests/it/gitcafe.rs` against a stand-in for
the network. No real host was asked.

Acting: merge, close, reopen, draft, ready, landing and restacking a stack, and a review's verdict
(`tests/upstream/gitcafe_write.mjs`). A review takes no line comments, as upstream's. Unlike
upstream: a write without an answer says it may have been done, a stack operation that stops says
that lower layers may have landed, and a stack without a revision is not acted on.

- Capabilities name only what is built.
- Edits (`gitcafe_edit.rs`: title, body, a comment), labels, reviewers and reactions
  (`gitcafe_people.rs`) and the menus of labels, authors and reviewers (those two and
  `gitcafe_options.rs`, which `filterOptions` asks beside GitHub) are compared with upstream in
  `tests/upstream/gitcafe_editing.mjs`. Unlike upstream: reviewers or labels cut short after ten
  pages are not written back, which would take off the ones not read, and a reaction not found in a
  list cut short is not said to be taken back.
- Upstream reads no checks alone for this host: `pullRequests.checks` answers null and the watch does
  not poll running checks.
- No viewed ticks (upstream's provider has none). A linked pull request's stack is not synced.
- Publishing (`gitcafe_repository.rs`): one request to make the repository, then its admission is
  asked every half second for 30 seconds. Unlike upstream the reader is told when it may have been
  made, and that GitCafe has it but it is blocked or still being made, and nothing is pushed to a
  repository other than the one asked for. Discovery asks `cafe` with the token saved in Settings
  (`discovery/gitcafe.rs`). Expectations: `tests/upstream/gitcafe_publish.mjs`.
- Check logs and re-runs (`gitcafe_logs.rs`; `tests/upstream/gitcafe_logs.mjs`): a log is one the
  GitHub mirror ran, only a GitCafe Actions run can run again. Unlike upstream, a re-run that fails
  after another run started is said per check, and one without a clear answer says so.
- A host that answers "too many requests" is not left alone afterwards, as upstream leaves it.

## GitCafe: a checkout's pull request (`branch/gitcafe.rs`, `gitcafe_repository.rs`)

A branch's own pull request (a fork's by `owner:branch`), one named by number or page, opening
one, checking one out as a thread (a fork's as `pr-<n>/<branch>`), the default branch and the
addresses to clone, the Add-project lookup too. `tests/it/gitcafe_branch.rs` replays the `forge`
cases of `tests/upstream/gitcafe.mjs` against a stand-in and a repository on disk; no real host
was asked. The `cafe` CLI is not run. As upstream: GitCafe is not told of a draft, and there is
no forced checkout. Unlike upstream: a branch's list stops after 10 pages, an opening with no
clear answer says that it may have been done, a branch name from the host that git could
read as an option or a refspec is refused, and a checkout in the folder never points a local
branch that exists at another upstream: it is moved forward to the pull request's head, or the
checkout fails. The Git menu and the agents' tool open a pull request (`talia-git-actions`,
`tests/it/gitcafe.rs`), and a thread's checkout asks GitCafe for no `refs/pull/<n>/head`.
`PullRequestsFeature::with_hosted_stand` gives a test a host of its own.

## TanStack Source: pull request pages, acting and publishing

`src/tanstack{,_json,_listing,_page,_write,_logs,_repository}.rs`, `branch/tanstack.rs` and
`discovery/tanstack.rs`, over `Api`. Built: the list, preview, summary, detail with its checks,
stack, activity, diff, file contents; comment, line comments, reply, resolve and review; merge
and squash, close and reopen, draft and ready, updating the branch, auto-merge, revert; editing
the title, body and comments; asking for review by username; labels; checks' logs and re-runs;
the pull request of a branch, checking one out as a thread, repository lookups, publishing and
the account name. Reads, answers and writes are compared with upstream's provider under Node
against a stand-in (`tests/upstream/tanstack.mjs`); no real host was asked. The `branches`
cases recorded there are not yet replayed.

A checkout of a private pull request writes the branch's private note before the branch has the
commits, so a checkout that is stopped leaves none without it. A failed fetch takes the note it
wrote back and leaves an older one. The branch is only made, never moved or removed: one that
somebody else made under the name in the meantime stays as it is, and noted. `pushRemote`, which
sends git's own push of the branch to the private repository, is written with the note and put back
to what it was when the checkout fails, except on a branch that was made with the private commits.

A merge lands every layer below on its own, so the agents' `stack` merge is sent as a plain one
(`mergeLandsStack`). Unlike upstream: a range that runs backwards on one side of the diff is
refused, not shortened; a write with no answer or a 5xx says that it may have been done; a label
already off is not a failure, and a half-done removal names what stayed; a re-run that fails
after another started is told per check.

Missing beside upstream: the live stream of a pull request's changes, the private media proxy,
the host-wide pause after a rate limit, and a private pull request from a branch. A review's
verdict carries no commit in the host's API, so the head is only checked just before it.

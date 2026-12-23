# talia-git-actions

What a user does with git in the web app, beside following the branch.

## What exists

- `review.getDiffPreview`, `review.getDiffFileContents`, `review.getBranchCommits`. The git
  commands are in `talia-git/src/review/`; this crate has the methods, the errors and which
  folders may be read (`workspace/KnownWorkspaces.ts`).
- `git.runStackedAction` for commit, push and opening a pull request: hooks and their output, chosen files, a new
  feature branch, a new upstream, progress events, the closing notice. After a push the project's
  pull requests are read again (`PullRequestCreation::pushed`, upstream's `refreshPushedPullRequests`). The git commands are in
  `talia-git/src/actions/`; the checkout lease, the idle check and the status refresh come from
  `talia-vcs` (`GitActionHost`). No turn starts in the checkout while a step changes files or
  the branch; during the push one may.
- A commit without a typed message gets one from a model (and a new branch its name, in the
  same question, as upstream): the prompt, the diff's limits, the writing style of the project
  and the cleaning of the answer are here (`writing.rs`), the call is the kernel's
  `SourceControlModel`, which `talia-launch` provides with `claude -p` and the model of
  `sourceControlWriterModelSelection`. With the repository-conventions style the repository's
  `CLAUDE.md` goes along only where that writer is Claude (`claude_writes`); `AGENTS.md` always.
  As upstream, a Claude writer that cannot write and is stood in for still sends it to the stand-in.
- The description's template is the forge's own: GitHub's places, or for GitLab
  `.gitlab/merge_request_templates/default.md`, or for Azure DevOps the first
  `pull_request_template` of `.azuredevops/`, `.vsts/`, `docs/` or the root, or Forgejo's paths
  (`template.rs`, compared by `tests/upstream/templates.sh`).
- A pull request on GitHub, GitLab, Bitbucket, Azure DevOps, Cursor Origin, Forgejo and TanStack
  Source, from the git menu and from `pull_request_create`: its base, the one already open, the repository's template, the
  digest of the thread's messages and the models that ran, title and body from the model, and the
  link to the thread (`pull_request.rs`, `template.rs`, `thread_context.rs`). The host itself is
  asked through the kernel's `PullRequestCreation`, which `talia-pull-requests` provides.
- `git.resolvePullRequest` and `git.preparePullRequestThread` (`prepare.rs`): "Check out", "Fix
  in a thread" and the dialog behind the composer's branch list. A pull request opens in the
  project's folder or in a worktree; one from a fork gets a remote and a branch of its own, one
  that has ended starts at its last commit. GitHub is asked through the kernel's
  `PullRequestCheckout` (`talia-pull-requests`), the git commands are in
  `talia-git/src/change_requests.rs`, new worktrees and setup scripts come from `GitActionHost`.
- Without a forge login the change request actions answer as upstream does: `gh` installed or
  not for GitHub, no provider for other hosts. A commit and push happen first, as upstream.
- Proof: `tests/upstream/record.sh` runs upstream's server on the cases in `cases/` and records
  its answers; `cargo test` replays them. Not compared: `generatedAt`, the completion token, the
  length of git's output in errors, error causes (talia sends none on a text generation
  error), how long a hook took, and whether a line of
  output came before or after a hook event. The tests run with a `bin` of links to the programs
  they need, so that the machine's `gh` cannot show, and compare `git worktree list` without
  its column padding, which differs from one git to another.
- Pull requests are compared against a fake GitHub (`upstream/github.mjs`, `it/github.rs`):
  results, the requests that change or decide something, and the questions to the model. The
  server's own status lookups are left out, as they are made when it pleases.
- The browser walk opens one in the web app (`a pull request from the git menu`) and works on
  somebody else's (`a pull request as a thread`): the server is led to the fake GitHub by a `gh` that names a socket in `http_unix_socket`, which
  `talia-pull-requests` honours for TLS hosts, as upstream's client does.

## What opening a pull request does to what is there

As upstream, by its recorded answers (`cases/pr_*.json`), but for the last two points.

- In the folder: with changes to tracked files nothing happens. The branch is switched to, or
  made, and only ever fast-forwarded. One that has diverged is an error and keeps its commits,
  but the folder is on it then. While a run works in the folder it is refused.
- In a worktree: a branch that is checked out nowhere gets a new one. A branch that has a
  worktree is opened there; that worktree moves only when it is clean and either goes forward or
  loses nothing but a head that was published (kept at `refs/t3code/pre-refresh`).
  A branch that is checked out in the project's folder is an error.
- A checkout that could not be brought to the pull request's head opens all the same, with
  `isOnPullRequestHead: false`; the page then warns that its code may differ.
- **Not as upstream:** a worktree that `ImportedWork` names, or one below the home of the server
  that the data came from, is opened but neither moved nor set up again, and its branch's
  upstream is left alone. That server may be running with an agent in there, and this one
  cannot see it: moving the files would change the code under that agent. If the worktree is
  behind, the page gives the warning above. A folder that both servers have as a project is
  switched only when nothing at all is uncommitted (upstream lets new files be). What is left:
  a clean folder is switched even while the other server's agent reads or is about to write in
  it, and a worktree that the other server made outside its home after the import is not known.
- **Not as upstream:** a client that leaves does not stop a checkout that has begun.

**Not as upstream:** a branch in a private companion of TanStack Source (`owner/name.private`, as
the head or as where a push goes) gets no new pull request: its title and description would be
written from private commits into the public repository, where upstream opens it. One that is
open already is still found (the list is asked by the branch's name). Upstream's own way there is
`private: true`, which is not built; `pull_request_create` says so and does not advise a public one.

## For agents

`agent.rs` is `createPullRequest` of `GitManager.ts` (`talia_kernel::AgentPullRequests`), behind the MCP tool `pull_request_create`: push where it is needed and open with the agent's title, description, base and draft, for the branch of this or another worktree. A caller below full access pushes either with git's hooks off, the configured ones too (`hook.<name>.enabled=false`), or with only the hooks a person approved (`talia_git`'s `pushing_approved`): it is told which before the push, and again if they changed by the time the push starts. Git 2.43 here runs no configured hooks, so only the arguments are tested, not their effect. `it::agent` proves it over real repositories; its refusals were read in upstream's source, not recorded.

## A worktree git did not finish

A stacked action, the agents' `pull_request_create` and checking a pull request out in place
refuse there before anything is staged (`GitActionHost::unfinished`, `talia-vcs`'s `half.rs`).
Upstream has no such check.

## Missing

- `sourceControl.publishRepository`.
  (Lookup, clone and discovery are `talia-pull-requests`'.)
- Opening a pull request on GitCafe, and a `private` one on TanStack Source: upstream does
  both, here they are refused.
- Forges other than GitHub without a login answer with a sentence of our own, not compared.
- Upstream keeps a copy of the index with fresh stats between reads. That only saves time.
- `branchChanges` of the status (`readBranchChangeTotals`) is `talia-git`'s (`status/branch.rs`).

## Surprises

- A preview writes one object to the repository: the empty blob, by `git add --intent-to-add`
  on a private index. The user's index is only read.
- Upstream cuts an over-long patch without the `[truncated]` marker that other reads add.
- `git diff` keeps some user settings: the shape is fixed by flags (`REVIEW_DIFF_ARGS`), not by
  clearing the config.
- The order of hook output and hook events differs from run to run in upstream too: it reads
  git's trace whenever the file watcher gets to it. talia takes a hook's start before any line
  that follows it.
- The RPC server aborts a stream's task when the client leaves, so the action runs in a task of
  its own: that is what lets a commit that is interrupted put the index back.
- The web app drops a pick from the branch list, with the menu closed and nothing said, while
  `vcs.listRefs` is unanswered (`isInitialBranchesLoadPending`). The walk waits for it.
- A host that upstream does not know but `gh` has a login for is GitHub to it, not to talia.
- Upstream disables credential prompts only for the background fetch, not for the push.

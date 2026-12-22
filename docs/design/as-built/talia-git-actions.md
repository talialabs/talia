# talia-git-actions

What a user does with git in the web app, beside following the branch.

## What exists

- `review.getDiffPreview`, `review.getDiffFileContents`, `review.getBranchCommits`. The git
  commands are in `talia-git/src/review/`; this crate has the methods, the errors and which
  folders may be read (`workspace/KnownWorkspaces.ts`).
- `git.runStackedAction` for commit, push and opening a pull request: hooks and their output, chosen files, a new
  feature branch, a new upstream, progress events, the closing notice. The git commands are in
  `talia-git/src/actions/`; the checkout lease, the idle check and the status refresh come from
  `talia-vcs` (`GitActionHost`).
- A commit without a typed message gets one from a model (and a new branch its name, in the
  same question, as upstream): the prompt, the diff's limits, the writing style of the project
  and the cleaning of the answer are here (`writing.rs`), the call is the kernel's
  `SourceControlModel`, which `talia-launch` provides with `claude -p` and the model of
  `sourceControlWriterModelSelection`.
- A pull request on GitHub: its base, the one already open, the repository's template, the
  digest of the thread's messages and the models that ran, title and body from the model, and the
  link to the thread (`pull_request.rs`, `template.rs`, `thread_context.rs`). GitHub itself is
  asked through the kernel's `PullRequestCreation`, which `talia-pull-requests` provides.
- Without a forge login the change request actions answer as upstream does: `gh` installed or
  not for GitHub, no provider for other hosts. A commit and push happen first, as upstream.
- Proof: `tests/upstream/record.sh` runs upstream's server on the cases in `cases/` and records
  its answers; `cargo test` replays them. Not compared: `generatedAt`, the completion token, the
  length of git's output in errors, error causes (talia sends none on a text generation
  error), how long a hook took, and whether a line of
  output came before or after a hook event.
- Pull requests are compared against a fake GitHub (`upstream/github.mjs`, `it/github.rs`):
  results, the requests that change or decide something, and the questions to the model. The
  server's own status lookups are left out, as they are made when it pleases.
- The browser walk opens one in the web app (`a pull request from the git menu`): the server is
  led to the fake GitHub by a `gh` that names a socket in `http_unix_socket`, which
  `talia-pull-requests` honours for TLS hosts, as upstream's client does.

## Missing

- `git.resolvePullRequest`, `git.preparePullRequestThread`, `sourceControl.publishRepository`.
  (Lookup, clone and discovery are `talia-pull-requests`'.)
- Pull requests on forges other than GitHub.
- A forked thread's digest lacks what it inherited from the thread it came from.
- Upstream's `refreshPushedPullRequests` after a push.
- A run is not held back from starting while a commit is being made (upstream's turn-start
  lease).
- Only Claude writes: a writer set to another provider gets Claude's small model.
- Forges other than GitHub without a login answer with a sentence of our own, not compared.
- Text in GB18030 or EUC-KR is read as UTF-8 with replacement characters.
- Upstream keeps a copy of the index with fresh stats between reads. That only saves time.
- `branchChanges` of the status (`readBranchChangeTotals`) is `talia-vcs`'s.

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
- Upstream disables credential prompts only for the background fetch, not for the push.

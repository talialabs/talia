# talia-git-actions

What a user does with git in the web app, beside following the branch.

## What exists

- `review.getDiffPreview`, `review.getDiffFileContents`, `review.getBranchCommits`. The git
  commands are in `talia-git/src/review/`; this crate has the methods, the errors and which
  folders may be read (`workspace/KnownWorkspaces.ts`).
- Proof: `tests/upstream/record.sh` runs upstream's server on the cases in `cases/` and records
  its answers; `cargo test` replays them. Only `generatedAt`, the completion token, the length
  of git's output in errors and error causes are not compared.

## Missing

- Text in GB18030 or EUC-KR is read as UTF-8 with replacement characters.
- Upstream keeps a copy of the index with fresh stats between reads. That only saves time.
- `branchChanges` of the status (`readBranchChangeTotals`) is `talia-vcs`'s.

## Surprises

- A preview writes one object to the repository: the empty blob, by `git add --intent-to-add`
  on a private index. The user's index is only read.
- Upstream cuts an over-long patch without the `[truncated]` marker that other reads add.
- `git diff` keeps some user settings: the shape is fixed by flags (`REVIEW_DIFF_ARGS`), not by
  clearing the config.

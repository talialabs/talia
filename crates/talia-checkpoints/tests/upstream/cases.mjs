// The folders and turns that record.mjs runs through upstream's checkpoint
// services and tests/it through talia-checkpoints. Plain data.
//
// `setup` runs in $ROOT/repo, a new repository unless `git: false`. `cwd` is
// the thread's folder, `repo` when left out. The steps:
//   { start: n, source? }   the scope of run n and the baseline before it
//   { sh: [...], in? }      what happens in the folder
//   { end: n, status?, stop? }  how the run is stored when the capture starts
//   { capture: n }          the effect `checkpoint.capture`
//   { restore: n }          puts the folder back to the checkpoint of run n
//   { undo: n }             a rewind with files to run n, in a task folder:
//                           `task: { projectIsWorktree }`
//   { deleteStale: [n] }    drops the refs of the checkpoints of these runs
//   { remove: name }        deletes the file or folder $ROOT/name
//   { diffs: [...] }        calls of getTurnDiff, or of getFullThreadDiff
//                           when there is no `fromTurnCount`
//   { reach: {...} }        the thread reaches these from now on
// `reaches` names the other repositories the thread reaches, below $ROOT:
// { folders: [{ name, path, source? }], submodules: [...] }, `source` being the
// checkout of the project that `path` stands in for. `null`: they cannot be read.

const BASE = [
  "printf 'one\\ntwo\\nthree\\n' > a.txt",
  "mkdir dir && printf 'b\\n' > dir/b.txt",
  "printf 'old name\\nwith some lines\\nto find it again\\n' > old.txt",
  "printf '*.log\\nignored/\\n' > .gitignore",
  "git add -A && git commit -qm base",
];
const EDIT = [
  "printf 'one\\nTWO\\nthree\\nfour\\n' > a.txt",
  "rm dir/b.txt",
  "git mv old.txt renamed.txt",
  "printf 'new\\n' > new.txt && printf 'x' > 'ü name.txt'",
  "printf 'noise\\n' > debug.log && mkdir ignored && printf 'z\\n' > ignored/z.txt",
];
const turn = (n, sh, { start = {}, end = {} } = {}) => [
  { start: n, ...start },
  ...(sh.length === 0 ? [] : [{ sh }]),
  { end: n, ...end },
  { capture: n },
];
const range = (fromTurnCount, toTurnCount, more) => ({ fromTurnCount, toTurnCount, ...more });
const whole = (toTurnCount, more) => ({ toTurnCount, ...more });
/** The ref of the thread's checkpoint n, for the shell. */
const ref = (n) => `$(git for-each-ref --format='%(refname)' | grep '/ordinal/${n}$')`;

/** A new repository in $ROOT/`path` with one file, from $ROOT/repo. */
const repository = (path) =>
  `git init -q ../${path} && printf 'one\\n' > ../${path}/file.txt && ` +
  `git -C ../${path} add -A && git -C ../${path} commit -qm first`;
const reach = (...paths) => ({
  folders: paths.map((path) => ({ name: path.split("/").at(-1), path })),
});

/** A folder with worktrees of two repositories, itself none. */
const TASK = {
  git: false,
  setup: [
    repository("project/api"),
    repository("project/web"),
    "git -C ../project/api worktree add -q -b task $PWD/api",
    "git -C ../project/web worktree add -q -b task $PWD/web",
  ],
  reaches: {
    folders: [
      { name: "api", path: "repo/api", source: "project/api" },
      { name: "web", path: "repo/web", source: "project/web" },
    ],
  },
};

export const cases = [
  {
    name: "repositories_in_a_plain_folder",
    git: false,
    setup: ["printf 'notes\\n' > notes.txt", repository("repo/api"), repository("repo/web")],
    reaches: reach("repo/api", "repo/web"),
    steps: [
      ...turn(1, ["printf 'two\\n' >> api/file.txt && printf 'new\\n' > api/new.txt"]),
      ...turn(2, ["printf 'two\\n' >> web/file.txt"]),
      ...turn(3, []),
      ...turn(4, ["git -C api add -A && git -C api commit -qm work"]),
      ...turn(5, ["git -C web checkout -q -- . && rm api/new.txt"]),
      { diffs: [range(0, 1), range(1, 2), range(2, 3), range(3, 4), range(4, 5), range(1, 4)] },
      { diffs: [whole(0), whole(1), whole(5), range(2, 2), range(5, 6)] },
      { sh: ["rm -rf web"] },
      { diffs: [whole(5), range(1, 2)] },
    ],
  },
  {
    name: "repositories_with_uncommitted_work",
    setup: [
      ...BASE,
      repository("beside"),
      repository("other"),
      "printf 'mine\\n' > ../beside/mine.txt && printf 'mine\\n' >> ../other/file.txt",
    ],
    reaches: reach("beside", "other"),
    steps: [
      ...turn(1, ["printf 'agent\\n' >> ../beside/mine.txt"]),
      ...turn(2, []),
      { sh: ["printf 'by hand\\n' > ../beside/hand.txt"] },
      ...turn(3, ["printf 'x\\n' > a.txt"]),
      ...turn(4, ["git -C ../other checkout -q -- ."]),
      ...turn(5, ["printf 'again\\n' >> ../other/file.txt"]),
      { diffs: [range(0, 1), range(1, 2), range(2, 3), range(3, 5), whole(5)] },
    ],
  },
  {
    name: "repositories_inside_a_checkout",
    setup: [
      repository("inner"),
      ...BASE,
      "git -c protocol.file.allow=always submodule --quiet add ../inner sub && git commit -qm sub",
      repository("repo/clone"),
      repository("repo/clone/deeper"),
      "printf 'tools/\\n' >> .gitignore",
      repository("repo/tools"),
    ],
    reaches: {
      ...reach("repo/clone", "repo/clone/deeper", "repo/tools"),
      submodules: [{ name: "sub", path: "repo/sub" }],
    },
    steps: [
      ...turn(1, [
        "printf 'x\\n' > a.txt && printf 'x\\n' >> clone/file.txt && printf 'x\\n' >> sub/file.txt",
        "printf 'x\\n' >> clone/deeper/file.txt && printf 'x\\n' >> tools/file.txt",
      ]),
      ...turn(2, [
        "git -C sub commit -qam 'in the submodule' && git -C clone commit -qam 'in the clone'",
      ]),
      { diffs: [range(0, 1), range(1, 2), whole(2)] },
    ],
  },
  {
    name: "repositories_of_a_task_folder",
    ...TASK,
    steps: [
      ...turn(1, ["printf 'two\\n' >> api/file.txt"]),
      ...turn(2, ["git -C api commit -qam two && printf 'x\\n' > web/x.txt"]),
      { diffs: [range(0, 1), range(1, 2), whole(2)] },
    ],
  },
  ...[0, 1, 2].map((undo) => ({
    name: `undo_to_run_${undo}_in_a_linked_folder`,
    ...TASK,
    task: { projectIsWorktree: false },
    steps: [
      ...turn(1, ["printf 'one\\n' >> api/file.txt && printf 'kept\\n' > web/mine.txt"]),
      ...turn(2, [
        "printf 'two\\n' >> api/file.txt && printf 'new\\n' > api/new.txt && rm web/file.txt",
        "git -C web add -A && git -C web commit -qm gone",
      ]),
      { sh: ["printf 'by hand\\n' > api/later.txt && printf 'by hand\\n' > web/mine.txt"] },
      { undo },
    ],
  })),
  {
    // Only the project of the task folder is a repository of its own here.
    name: "undo_in_a_worktree_with_repositories",
    setup: [...BASE, ...TASK.setup, "printf 'api/\\nweb/\\n' >> .git/info/exclude"],
    reaches: TASK.reaches,
    task: { projectIsWorktree: true },
    steps: [
      ...turn(1, ["printf 'one\\n' >> api/file.txt && printf 'one\\n' > new.txt"]),
      ...turn(2, ["printf 'two\\n' >> api/file.txt && printf 'two\\n' > new.txt"]),
      { sh: ["printf 'by hand\\n' > web/mine.txt"] },
      { undo: 1 },
    ],
  },
  {
    name: "undo_with_a_repository_nobody_had_seen",
    ...TASK,
    task: { projectIsWorktree: false },
    reaches: { folders: TASK.reaches.folders.slice(0, 1) },
    steps: [
      ...turn(1, ["printf 'one\\n' >> api/file.txt"]),
      { start: 2 },
      { sh: ["printf 'two\\n' >> api/file.txt && printf 'two\\n' >> web/file.txt"] },
      { reach: TASK.reaches },
      { end: 2 },
      { capture: 2 },
      { undo: 1 },
    ],
  },
  {
    name: "undo_with_nothing_to_restore",
    ...TASK,
    task: { projectIsWorktree: false },
    steps: [...turn(1, []), ...turn(2, []), { sh: ["printf 'by hand\\n' > api/file.txt"] }, { undo: 1 }],
  },
  {
    name: "undo_with_repositories_that_cannot_be_read",
    ...TASK,
    task: { projectIsWorktree: false },
    steps: [...turn(1, ["printf 'one\\n' >> api/file.txt"]), { reach: null }, { undo: 0 }],
  },
  {
    name: "undo_when_one_snapshot_is_gone",
    ...TASK,
    task: { projectIsWorktree: false },
    steps: [
      ...turn(1, ["printf 'one\\n' >> api/file.txt && printf 'one\\n' >> web/file.txt"]),
      { sh: ["cd web && git for-each-ref --format='delete %(refname)' refs/t3 | git update-ref --stdin"] },
      { undo: 0 },
    ],
  },
  {
    // The first is back at the start by then.
    name: "undo_that_fails_in_the_second_repository",
    waits: true,
    ...TASK,
    task: { projectIsWorktree: false },
    steps: [
      ...turn(1, ["printf 'one\\n' >> api/file.txt && printf 'one\\n' >> web/file.txt"]),
      { sh: ["printf 'by hand\\n' > api/mine.txt", "touch $(git -C web rev-parse --absolute-git-dir)/index.lock"] },
      { undo: 0 },
    ],
  },
  {
    name: "repositories_that_come_and_go",
    setup: [...BASE, repository("one"), repository("two")],
    reaches: reach("one"),
    steps: [
      ...turn(1, ["printf 'x\\n' >> ../one/file.txt"]),
      { start: 2 },
      { sh: ["printf 'x\\n' >> ../two/file.txt && printf 'y\\n' >> ../one/file.txt"] },
      { reach: { folders: [{ name: "Uno", path: "one" }, { name: "two", path: "two" }] } },
      { end: 2 },
      { capture: 2 },
      ...turn(3, ["printf 'z\\n' >> ../two/file.txt"]),
      { reach: reach("two") },
      ...turn(4, ["printf 'z\\n' >> ../one/file.txt"]),
      { reach: null },
      ...turn(5, ["printf 'z\\n' >> ../two/file.txt"]),
      { diffs: [range(0, 1), range(1, 2), range(2, 3), whole(5)] },
    ],
  },
  {
    name: "repositories_switched_and_pulled",
    setup: [
      ...BASE,
      repository("far"),
      "git clone -q ../far ../near",
      "printf 'more\\n' > ../far/more.txt && git -C ../far add -A && git -C ../far commit -qm more",
    ],
    reaches: reach("near"),
    steps: [
      ...turn(1, ["git -C ../near pull -q"]),
      ...turn(2, ["git -C ../near switch -qc topic && printf 'x\\n' > ../near/x.txt"]),
      ...turn(3, ["git -C ../near add -A && git -C ../near commit -qm x"]),
      ...turn(4, ["git -C ../near switch -q -"]),
      { diffs: [range(0, 1), range(1, 2), range(2, 3), range(3, 4), whole(4)] },
    ],
  },
  {
    name: "repositories_with_large_patches",
    setup: [...BASE, repository("one"), repository("two")],
    reaches: reach("one", "two"),
    steps: [
      ...turn(1, [
        "yes 'a line of the thread' | head -200000 > large.txt",
        "yes 'a line of one of them' | head -300000 > ../one/large.txt",
        "yes 'and of the other one' | head -300000 > ../two/large.txt && printf 'x\\n' > ../two/z.txt",
      ]),
      { diffs: [whole(1)] },
    ],
  },
  {
    name: "repositories_without_a_commit_or_gone",
    setup: [...BASE, "git init -q ../empty", repository("gone")],
    reaches: reach("empty", "gone"),
    steps: [
      { start: 1 },
      { sh: ["printf 'x\\n' > ../empty/x.txt"] },
      { remove: "gone" },
      { end: 1 },
      { capture: 1 },
      ...turn(2, ["git -C ../empty add -A && git -C ../empty commit -qm x"]),
    ],
  },
  {
    name: "repositories_of_a_side_chat",
    sideChat: true,
    setup: [...BASE, repository("beside")],
    reaches: reach("beside"),
    steps: [{ sh: ["printf 'x\\n' >> ../beside/file.txt"] }, { end: 1 }, { capture: 1 }],
  },
  { name: "no_changes", setup: BASE, steps: [...turn(1, []), ...turn(2, [])] },
  {
    name: "edited_added_deleted_renamed_ignored",
    setup: BASE,
    steps: [
      ...turn(1, EDIT),
      ...turn(2, ["printf 'again\\n' >> new.txt"]),
      ...turn(3, []),
      ...turn(4, ["git checkout -q -- . && rm -f new.txt"]),
    ],
  },
  {
    name: "uncommitted_before_the_thread",
    setup: [...BASE, "printf 'mine\\n' >> a.txt && printf 'u\\n' > untracked.txt"],
    steps: turn(1, ["printf 'agent\\n' >> a.txt"]),
  },
  {
    name: "large_and_binary_files",
    setup: BASE,
    steps: turn(1, [
      "seq 1 400000 > large.txt",
      "head -c 5000000 /dev/zero > zeros.bin",
      "printf 'PNG\\0\\1\\2' > picture.png",
    ]),
  },
  {
    name: "folder_without_git",
    git: false,
    setup: ["printf 'a\\n' > a.txt"],
    steps: [...turn(1, ["printf 'b\\n' > b.txt"]), ...turn(2, [])],
  },
  {
    name: "git_init_during_the_run",
    git: false,
    setup: ["printf 'a\\n' > a.txt"],
    steps: [
      ...turn(1, ["git init -q . && printf 'b\\n' > b.txt"]),
      ...turn(2, ["printf 'c\\n' > c.txt"]),
    ],
  },
  {
    name: "no_commits",
    setup: ["printf 'a\\n' > a.txt"],
    steps: [
      ...turn(1, ["printf 'b\\n' > b.txt"]),
      ...turn(2, ["git add -A && git commit -qm first && printf 'c\\n' > c.txt"]),
    ],
  },
  { name: "empty_repository", setup: [], steps: turn(1, []) },
  {
    name: "worktree",
    setup: [...BASE, "git worktree add -q -b topic ../tree"],
    cwd: "tree",
    steps: turn(1, ["printf 'in the worktree\\n' > a.txt && git rm -q old.txt"]),
  },
  {
    name: "folder_below_the_repository",
    setup: BASE,
    cwd: "repo/dir",
    steps: turn(1, ["printf 'c\\n' > c.txt && printf 'outside\\n' > ../a.txt"]),
  },
  {
    name: "edits_between_the_runs",
    setup: BASE,
    steps: [
      ...turn(1, ["printf 'first\\n' > first.txt"]),
      { sh: ["printf 'by hand\\n' > hand.txt"] },
      ...turn(2, ["printf 'second\\n' > second.txt"]),
    ],
  },
  {
    name: "run_started_again",
    setup: BASE,
    steps: [
      { start: 1 },
      { sh: ["printf 'first attempt\\n' > a.txt"] },
      ...turn(1, ["printf 'second attempt\\n' > new.txt"]),
      { start: 2 },
      { sh: ["printf 'first attempt\\n' > b.txt"] },
      ...turn(2, ["printf 'second attempt\\n' > c.txt"]),
    ],
  },
  {
    name: "copied_baseline",
    setup: BASE,
    steps: [
      ...turn(1, ["printf 'first\\n' > first.txt"]),
      // Run 2 was cancelled in the queue.
      ...turn(3, ["printf 'third\\n' > third.txt"], { start: { source: 1 } }),
      ...turn(5, ["printf 'fifth\\n' > fifth.txt"], { start: { source: 7 } }),
    ],
  },
  {
    name: "without_baseline",
    setup: BASE,
    steps: [
      { sh: ["printf 'changed\\n' > a.txt"] },
      { end: 1 },
      { capture: 1 },
      { sh: ["printf 'changed again\\n' > a.txt"] },
      { end: 3 },
      { capture: 3 },
    ],
  },
  {
    name: "switched_and_pulled",
    setup: [
      ...BASE,
      "git switch -q -c other && printf 'theirs\\n' > theirs.txt && git add -A && git commit -qm theirs",
      "git switch -q main",
    ],
    steps: [
      ...turn(1, ["git merge -q --ff-only other && printf 'mine\\n' > mine.txt"]),
      ...turn(2, ["git switch -q -c topic HEAD~1 && printf 'topic\\n' > topic.txt"]),
      ...turn(3, ["git add -A && git commit -qm done"]),
    ],
  },
  {
    name: "submodule",
    setup: [
      "git init -q ../inner && printf 'i\\n' > ../inner/i.txt",
      "git -C ../inner add -A && git -C ../inner commit -qm inner",
      ...BASE,
      "git -c protocol.file.allow=always submodule --quiet add ../inner sub && git commit -qm sub",
    ],
    steps: turn(1, ["printf 'more\\n' >> sub/i.txt && printf 'o\\n' > outer.txt"]),
  },
  {
    name: "unreadable_repository",
    setup: [...BASE, "git worktree add -q -b topic ../tree"],
    cwd: "tree",
    steps: [{ start: 1 }, { sh: ["printf 'gitdir: \\n' > .git"] }, { end: 1 }, { capture: 1 }],
  },
  { name: "folder_is_gone", setup: BASE, steps: [{ start: 1 }, { remove: "repo" }, { end: 1 }, { capture: 1 }] },
  {
    name: "locked_ref",
    waits: true,
    setup: BASE,
    steps: [
      { start: 1 },
      { sh: ["for d in .git/refs/t3/orchestration-v2/checkpoints/*/ordinal; do : > $d/1.lock; done"] },
      { end: 1 },
      { capture: 1 },
    ],
  },
  {
    name: "failed_run",
    setup: BASE,
    steps: turn(1, ["printf 'half\\n' > a.txt"], { end: { status: "failed" } }),
  },
  {
    name: "interrupted_run",
    setup: BASE,
    steps: turn(1, ["printf 'half\\n' > a.txt"], {
      end: { status: "interrupted", stop: { message: "Stopped", answered: true } },
    }),
  },
  {
    name: "stop_after_the_end",
    setup: BASE,
    steps: turn(1, ["printf 'done\\n' > a.txt"], { end: { stop: { message: "Too late" } } }),
  },
  {
    name: "stop_already_answered",
    setup: BASE,
    steps: turn(1, [], { end: { stop: { message: "Stopped", answered: true } } }),
  },
  {
    name: "waiting_run",
    setup: BASE,
    steps: turn(1, ["printf 'old\\n' > a.txt"], { end: { status: "waiting" } }),
  },
  {
    name: "waiting_run_with_stop",
    setup: BASE,
    steps: turn(1, [], { end: { status: "waiting", stop: { message: "Stop" } } }),
  },
  {
    name: "side_chat",
    setup: BASE,
    sideChat: true,
    steps: [{ sh: ["printf 'parent\\n' > a.txt"] }, { end: 1 }, { capture: 1 }, { end: 2 }, { capture: 2 }],
  },
  { name: "repeated", setup: BASE, steps: [...turn(1, EDIT), { capture: 1 }] },
  { name: "rolled_back", setup: BASE, steps: turn(1, EDIT, { end: { status: "rolled_back" } }) },
  { name: "still_running", setup: BASE, steps: turn(1, EDIT, { end: { status: "running" } }) },
  { name: "no_such_run", setup: BASE, steps: [{ start: 1 }, { capture: 2 }] },
  {
    name: "diffs_of_turns",
    setup: BASE,
    steps: [
      { diffs: [whole(0), whole(1), range(0, 0)] },
      ...turn(1, EDIT),
      ...turn(2, ["printf 'again\\n' >> new.txt && printf '  one\\nTWO\\n three\\nfour\\n' > a.txt"]),
      ...turn(3, []),
      ...turn(4, ["git checkout -q -- . && rm -f new.txt && git mv -k renamed.txt back.txt"]),
      {
        diffs: [
          range(0, 1),
          range(1, 2),
          range(1, 2, { ignoreWhitespace: false }),
          range(1, 2, { ignoreWhitespace: true }),
          range(2, 3),
          range(3, 4),
          range(1, 4),
          range(3, 3),
          range(9, 9),
          range(3, 5),
          whole(0),
          whole(2),
          whole(2, { ignoreWhitespace: false }),
          whole(4),
          whole(5),
          { threadId: "thread:other", ...range(0, 1) },
          { threadId: "thread:other", ...whole(1) },
          { threadId: "thread:other", ...whole(0) },
        ],
      },
    ],
  },
  {
    // Edits of the user between two turns are in no single turn, but in a longer range.
    name: "diffs_with_edits_between_the_turns",
    setup: BASE,
    steps: [
      ...turn(1, ["printf 'first\\n' > first.txt"]),
      { sh: ["printf 'user\\n' > user.txt"] },
      ...turn(2, ["printf 'second\\n' > second.txt"]),
      { diffs: [range(0, 1), range(1, 2), whole(2)] },
    ],
  },
  {
    // The others' commit is older than the turn.
    name: "diffs_without_what_git_brought",
    setup: [
      ...BASE,
      "git switch -q -c other && printf 'theirs\\n' > theirs.txt && printf 'five\\n' >> a.txt",
      "git add -A && GIT_COMMITTER_DATE='1600000000 +0000' git commit -qm theirs && git switch -q main",
    ],
    steps: [
      ...turn(1, [
        "git merge -q --ff-only other && printf 'mine\\n' > mine.txt && printf 'six\\n' >> a.txt",
      ]),
      ...turn(2, ["git switch -q -c topic HEAD~1 -f && printf 'topic\\n' > topic.txt"]),
      { diffs: [range(0, 1), range(1, 2), whole(2)] },
    ],
  },
  {
    name: "diffs_of_binary_files",
    setup: [...BASE, "printf 'PDF one\\n' > doc.pdf && git add -A && git commit -qm pdf"],
    steps: [
      ...turn(1, ["printf 'PDF two\\n' > doc.pdf && printf 'PNG\\0\\1' > p.png && chmod +x a.txt && ln -s a.txt link"]),
      { diffs: [range(0, 1)] },
    ],
  },
  {
    // Over 10,000,000 bytes, cut inside a character.
    name: "diffs_too_large",
    setup: BASE,
    steps: [
      ...turn(1, ["yes 'äöü€ a long line of text' | head -n 400000 > large.txt"]),
      { diffs: [range(0, 1), range(0, 1, { ignoreWhitespace: false })] },
    ],
  },
  {
    // More paths than one command line takes, so that the diff is made in parts.
    name: "diffs_of_many_files",
    setup: [
      ...BASE,
      "git switch -q -c other && printf 'theirs\\n' > theirs.txt",
      "git add -A && GIT_COMMITTER_DATE='1600000000 +0000' git commit -qm theirs && git switch -q main",
    ],
    steps: [
      ...turn(1, [
        "git merge -q --ff-only other && mkdir many",
        "for i in $(seq 1 700); do printf \"$i\\n\" > many/a-file-with-a-rather-long-name-$i.txt; done",
      ]),
      { diffs: [range(0, 1)] },
    ],
  },
  {
    name: "diffs_below_the_repository",
    setup: BASE,
    cwd: "repo/dir",
    steps: [
      ...turn(1, ["printf 'c\\n' > c.txt && printf 'above\\n' > ../above.txt"]),
      { diffs: [range(0, 1)] },
    ],
  },
  {
    name: "diffs_without_git",
    git: false,
    setup: ["printf 'a\\n' > a.txt"],
    steps: [
      ...turn(1, ["printf 'b\\n' > b.txt"]),
      { diffs: [range(0, 1), whole(1), range(0, 2)] },
      ...turn(2, ["git init -q . && printf 'c\\n' > c.txt"]),
      ...turn(3, ["printf 'd\\n' > d.txt"]),
      { diffs: [range(0, 1), range(1, 2), range(2, 3), whole(2), whole(3)] },
    ],
  },
  {
    name: "diffs_without_a_baseline",
    setup: BASE,
    steps: [
      { sh: ["printf 'changed\\n' > a.txt"] },
      { end: 1 },
      { capture: 1 },
      { start: 2 },
      { sh: ["printf 'changed again\\n' > a.txt"] },
      { end: 2 },
      { capture: 2 },
      { sh: ["printf 'and again\\n' > a.txt"] },
      { end: 4 },
      { capture: 4 },
      { diffs: [range(0, 1), range(1, 2), range(2, 3), range(2, 4), range(3, 4), whole(2), whole(4)] },
    ],
  },
  {
    // A checkpoint that failed: the turn after it starts from its own start.
    name: "diffs_around_a_failed_checkpoint",
    waits: true,
    setup: BASE,
    steps: [
      { start: 1 },
      { sh: ["for d in .git/refs/t3/orchestration-v2/checkpoints/*/ordinal; do : > $d/1.lock; done"] },
      { end: 1 },
      { capture: 1 },
      { sh: ["rm .git/refs/t3/orchestration-v2/checkpoints/*/ordinal/1.lock"] },
      ...turn(2, ["printf 'two\\n' > two.txt"]),
      ...turn(3, ["printf 'three\\n' > three.txt"]),
      { diffs: [range(0, 1), range(1, 2), range(2, 3), range(1, 3), whole(2), whole(3)] },
    ],
  },
  {
    name: "diffs_with_refs_gone",
    setup: BASE,
    steps: [
      ...turn(1, ["printf 'one\\n' > one.txt"]),
      ...turn(2, ["printf 'two\\n' > two.txt"]),
      ...turn(3, ["printf 'three\\n' > three.txt"]),
      { sh: [`git update-ref -d ${ref("2-start")}`, `git update-ref -d ${ref(1)}`] },
      { diffs: [range(0, 1), range(1, 2), range(2, 3), whole(3)] },
      { sh: [`git update-ref -d ${ref(0)}`] },
      { diffs: [range(0, 1), whole(3)] },
    ],
  },
  {
    // Stopped and failed turns count, turns taken back or still running do not.
    name: "diffs_by_how_the_run_ended",
    setup: BASE,
    steps: [
      ...turn(1, ["printf 'one\\n' > one.txt"], { end: { status: "interrupted" } }),
      ...turn(2, ["printf 'two\\n' > two.txt"], { end: { status: "failed" } }),
      ...turn(3, ["printf 'three\\n' > three.txt"], { end: { status: "cancelled" } }),
      { diffs: [range(0, 1), range(1, 2), range(2, 3), whole(3)] },
      { end: 3, status: "rolled_back" },
      { end: 1, status: "rolled_back" },
      { diffs: [range(0, 1), range(1, 2), range(2, 3), whole(2)] },
    ],
  },
  {
    name: "diffs_with_the_folder_gone",
    setup: BASE,
    steps: [
      ...turn(1, ["printf 'one\\n' > one.txt"]),
      ...turn(2, ["printf 'two\\n' > two.txt"]),
      { remove: "repo" },
      { diffs: [range(0, 1), range(1, 2)] },
    ],
  },
  {
    name: "restore_an_earlier_turn",
    setup: BASE,
    steps: [
      ...turn(1, EDIT),
      ...turn(2, [
        "printf 'two\\n' > a.txt && rm -r dir && mkdir -p later/deep && printf 'x\\n' > later/deep/x.txt",
        "printf 'noise\\n' > kept.log",
      ]),
      { sh: ["printf 'by hand\\n' > hand.txt && git add hand.txt && printf 'more\\n' >> a.txt"] },
      { restore: 1 },
      { deleteStale: [2] },
    ],
  },
  {
    name: "restore_the_start",
    setup: [...BASE, "printf 'not committed\\n' >> a.txt && git add a.txt && printf 'new\\n' > new.txt"],
    steps: [
      ...turn(1, EDIT),
      ...turn(2, ["git add -A && git commit -qm 'by the turn' && printf 'after\\n' > after.txt"]),
      { restore: 0 },
      { deleteStale: [1, 2] },
    ],
  },
  {
    name: "restore_after_a_switch",
    setup: BASE,
    steps: [
      ...turn(1, ["printf 'one\\n' > first.txt"]),
      ...turn(2, ["git switch -qc other && git rm -q old.txt && git commit -qam gone"]),
      { restore: 1 },
    ],
  },
  {
    name: "restore_below_the_repository",
    setup: BASE,
    cwd: "repo/dir",
    steps: [
      ...turn(1, ["printf 'c\\n' > c.txt"]),
      ...turn(2, ["rm b.txt c.txt && printf 'outside\\n' > ../a.txt"]),
      { restore: 1 },
    ],
  },
  {
    name: "restore_a_worktree",
    setup: [...BASE, "git worktree add -q -b topic ../tree"],
    cwd: "tree",
    steps: [
      ...turn(1, ["printf 'first\\n' > a.txt"]),
      ...turn(2, ["printf 'second\\n' > a.txt && printf 'in the main one\\n' > ../repo/a.txt"]),
      { restore: 1 },
    ],
  },
  {
    name: "restore_what_is_not_there",
    git: false,
    setup: ["printf 'a\\n' > a.txt"],
    steps: [
      ...turn(1, []),
      { restore: 1 },
      ...turn(2, ["git init -q . && printf 'b\\n' > b.txt"]),
      { sh: ["git for-each-ref --format='delete %(refname)' | git update-ref --stdin", "printf 'c\\n' > c.txt"] },
      { restore: 2 },
      { deleteStale: [2] },
    ],
  },
  {
    // The copy of the folder before the failed rewind stays, and is what the
    // folder goes back to when a later one fails too.
    name: "restore_with_a_locked_index",
    waits: true,
    setup: BASE,
    steps: [
      ...turn(1, ["printf 'first\\n' > a.txt"]),
      ...turn(2, ["printf 'second\\n' > a.txt"]),
      { sh: ["printf 'by hand\\n' > hand.txt && : > .git/index.lock"] },
      { restore: 1 },
      { sh: ["rm .git/index.lock && printf 'later\\n' > hand.txt"] },
      { restore: 1 },
    ],
  },
];

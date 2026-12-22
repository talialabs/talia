// The folders and turns that record.mjs runs through upstream's checkpoint
// services and tests/it through talia-checkpoints. Plain data.
//
// `setup` runs in $ROOT/repo, a new repository unless `git: false`. `cwd` is
// the thread's folder, `repo` when left out. The steps:
//   { start: n, source? }   the scope of run n and the baseline before it
//   { sh: [...], in? }      what happens in the folder
//   { end: n, status?, stop? }  how the run is stored when the capture starts
//   { capture: n }          the effect `checkpoint.capture`
//   { remove: name }        deletes the file or folder $ROOT/name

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

export const cases = [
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
];

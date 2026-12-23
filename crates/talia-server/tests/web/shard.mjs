// `--shard i/n` of the walk: its steps split between machines that work side by side.

/** Every part begins with these. */
const SETUP = ["sign in", "add a project"];
/** Every part ends its own threads with this: it looks at what the steps before it left. */
const AGAIN = "these threads after a restart";
/**
 * Seconds of the long steps on a GitHub runner, five walks side by side, each
 * with about six for every thread it leaves to be looked at after the restart.
 */
const SECONDS = {
  "a tool, a stop and an answer": 18,
  "a picture with a message": 20,
  "a document with a message": 10,
  "two threads at once": 14,
  "a queued message": 15,
  "a long thread": 36,
  "a thread of finished work, folded": 120,
  "undo, with and without files": 56,
  "a thread deleted with its worktree": 63,
  "a terminal": 18,
  "a commit from the git menu": 20,
  "a task handed to another thread": 20,
  "a task in a worktree of its own": 20,
  "another account": 40,
  "a fork": 80,
  "a side chat": 31,
  "a message found by its words": 48,
  "a page that loses its connection in a turn": 26,
  "publishing a project": 14,
  "a pull request from the git menu": 26,
  "a merge request from the git menu": 14,
  "the pull requests page": 19,
  "a pull request as a thread": 43,
  "the parts of a pull request page": 16,
  "a pull request on Bitbucket": 12,
  "a stack of pull requests rebased": 22,
  "a review guide of a pull request": 20,
  "a thread on Antigravity": 15,
  "another login for Antigravity": 17,
  "a thread of Codex": 31,
  "Antigravity installed from its settings": 20,
  "Claude Code installed by its own script": 20,
  "the issue trackers": 20,
  "the issues of GitLab": 14,
  "the issues of Forgejo": 14,
  "the issues of GitCafe and TanStack Source": 25,
  "every settings page": 130,
};

/**
 * The steps of part `index` (from 1) of `count`, in the order of the walk. A step
 * that needs one that is not part of the setup goes on in the thread that one
 * left, so the two stay together.
 */
export function shard(steps, index, count) {
  const units = [];
  const unitOf = new Map();
  for (const step of steps) {
    if (SETUP.includes(step.name) || step.name === AGAIN) continue;
    const before = (step.needs ?? []).find((name) => !SETUP.includes(name));
    let unit = before && unitOf.get(before);
    if (!unit) units.push((unit = []));
    unit.push(step);
    unitOf.set(step.name, unit);
  }
  // The longest first, each to the part with the least so far.
  const seconds = (unit) => unit.reduce((sum, step) => sum + (SECONDS[step.name] ?? 10), 0);
  const load = Array(count).fill(0);
  const mine = new Set();
  for (const unit of units.sort((a, b) => seconds(b) - seconds(a))) {
    const part = load.indexOf(Math.min(...load));
    load[part] += seconds(unit);
    if (part === index - 1) unit.forEach((step) => mine.add(step));
  }
  return steps.filter((step) => mine.has(step) || SETUP.includes(step.name) || step.name === AGAIN);
}

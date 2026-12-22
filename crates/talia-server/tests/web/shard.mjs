// `--shard i/n` of the walk: its steps split between machines that work side by side.

/** Every part begins with these. */
const SETUP = ["sign in", "add a project"];
/** Every part ends its own threads with this: it looks at what the steps before it left. */
const AGAIN = "these threads after a restart";
/** Seconds, roughly, of the long steps, with the check of their threads after a restart. */
const SECONDS = {
  "a tool, a stop and an answer": 20,
  "a long thread": 30,
  "undo, with and without files": 45,
  "a thread deleted with its worktree": 65,
  "a task handed to another thread": 20,
  "a task in a worktree of its own": 20,
  "another account": 40,
  "a fork": 70,
  "a side chat": 25,
  "a message found by its words": 40,
  "a page that loses its connection in a turn": 30,
  "a pull request as a thread": 40,
  "a thread of Codex": 30,
  "the parts of a pull request page": 30,
  "every settings page": 45,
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
  // Each unit to the part with the least so far.
  const load = Array(count).fill(0);
  const mine = new Set();
  for (const unit of units) {
    const part = load.indexOf(Math.min(...load));
    for (const step of unit) {
      load[part] += SECONDS[step.name] ?? 10;
      if (part === index - 1) mine.add(step);
    }
  }
  return steps.filter((step) => mine.has(step) || SETUP.includes(step.name) || step.name === AGAIN);
}

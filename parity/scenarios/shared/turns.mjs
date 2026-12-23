// Both sides of a scenario are played at once, in one process. A scenario whose
// own server records what it is asked takes turns, or a side's record holds
// what the other side asked too.
let last = Promise.resolve();

/** `run` as a scenario's, one side at a time. */
export const inTurns = (run) => async (t) => {
  const before = last;
  let done;
  last = new Promise((resolve) => (done = resolve));
  await before;
  try {
    await run(t);
  } finally {
    done();
  }
};

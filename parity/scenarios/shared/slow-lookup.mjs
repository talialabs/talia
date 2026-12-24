// A new project's row and the answer of its repository lookup reach an open
// sidebar in whichever order they are ready: the lookup goes first when it takes
// less than 25 ms. How long git takes is the machine's matter, so this `git`,
// first on both servers' PATH, holds the one call that only the lookup makes well
// past that and the row goes first on both. talia-shell's tests have both
// orders, on a paused clock.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const SLOW_LOOKUP = `#!/bin/sh
case "$*" in *"config --get-regexp"*gh-resolved*) sleep 0.3 ;; esac
exec /usr/bin/git "$@"
`;

/** For a scenario that adds a project while the sidebar's stream is open; call it before that. */
export function slowLookup(t) {
  writeFileSync(join(dirname(t.project), "bin", "git"), SLOW_LOOKUP, { mode: 0o755 });
}

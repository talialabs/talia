// The server of the comparison alone, for a trial of the app by hand or on another machine:
//   node native/looks/serve.mjs <program> <built web app> <file for the session> …
// It writes what the app reads at its start (session.json), a session of its own in each file, and runs until its
// input ends.
import { writeFileSync } from "node:fs";

import { makeWorld } from "./data.mjs";
import { THREADS } from "./turns.mjs";

const [server, web, ...files] = process.argv.slice(2);
if (!files.length) throw new Error("serve.mjs <program> <built web app> <file for the session>");
const world = await makeWorld({ server, web });
for (const file of files) writeFileSync(file, JSON.stringify(await world.session()), { mode: 0o600 });
console.log(JSON.stringify({ origin: world.origin, thread: THREADS[0].id, base: world.sandbox.base }));
process.stdin.resume();
await new Promise((resolve) => {
  for (const end of ["SIGINT", "SIGTERM"]) process.once(end, resolve);
  process.stdin.once("end", resolve);
});
await world.stop();
process.exit(0);

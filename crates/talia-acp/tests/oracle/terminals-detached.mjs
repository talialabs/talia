// Whether a program that detached itself outlives the release of its client
// terminal, and the end of them all after it, in upstream's own code. Prints
// what it saw; writes nothing here.
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import * as nodePath from "node:path";
import { bare, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const { makeAcpClientTerminals } = await load(
  "packages/provider-acp/src/server/clientTerminals.ts",
);
const folder = mkdtempSync(nodePath.join(tmpdir(), "detached-"));
const file = nodePath.join(folder, "pid");
const command = (start) =>
  `rm -f ${file}; ${start} sh -c 'echo $$ > ${file}; exec sleep 60' >/dev/null 2>&1 </dev/null & ` +
  `while ! [ -s ${file} ]; do sleep 0.05; done; echo ready`;
const alive = (pid) => {
  try {
    return !readFileSync(`/proc/${pid}/stat`, "utf8").split(") ").pop().startsWith("Z");
  } catch {
    return false;
  }
};
for (const [name, start] of [["in the terminal's group", ""], ["detached with setsid", "setsid"]]) {
  await Effect.runPromise(
    Effect.gen(function* () {
      const terminals = yield* makeAcpClientTerminals({
        defaultCwd: "/",
        shellCommands: true,
        environment: { PATH: "/usr/bin:/bin" },
        environmentForSession: () => undefined,
      });
      const { terminalId } = yield* terminals.create({ sessionId: "one", command: command(start) });
      const it = { sessionId: "one", terminalId };
      const exit = yield* terminals.waitForExit(it);
      const pid = Number(readFileSync(file, "utf8"));
      const before = alive(pid);
      yield* terminals.release(it);
      yield* Effect.sleep("500 millis");
      const after = alive(pid);
      yield* terminals.disposeAll;
      yield* Effect.sleep("500 millis");
      const afterDispose = alive(pid);
      console.log(JSON.stringify({ name, exit, before, afterRelease: after, afterDispose }));
      if (afterDispose) process.kill(pid, "SIGKILL");
    }).pipe(Effect.provide(NodeServices.layer)),
  );
}
rmSync(folder, { recursive: true });
process.exit(0);

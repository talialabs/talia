// A thread on Antigravity goes on in the copy where it was: upstream's own server
// and the scripted `agy` make a conversation, `talia import` takes it along while
// `agy` still has it open, and talia's next message in the thread reopens it, once
// somebody has signed in again.
//
//   scripts/heavy crates/talia-import/upstream/prove-antigravity target/debug/talia
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

import { UPSTREAM } from "../../../parity/lib/upstream.mjs";
import { antigravity } from "../../../parity/scenarios/shared/antigravity.mjs";
import { eventOf, openThread, sendMessage, turnEnds, watchThread } from "../../../parity/scenarios/shared/flows.mjs";

const run = (name) => import(`../../../parity/lib/run/${name}.mjs`);
const { createRoot, createSandbox, removeRoot } = await run("sandbox");
const { killEverything } = await run("server");
const { runSide } = await run("side");

const [binary, ...flags] = process.argv.slice(2);
const talia = resolve(binary);
const serve = "serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";
const root = createRoot();
process.on("exit", () => {
  killEverything();
  if (flags.includes("--keep")) console.log(`kept ${root}`);
  else removeRoot(root);
});
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));

let failed = 0;
const check = (what, holds, detail) => {
  console.log(`${holds ? "ok  " : "FAIL"}  ${what}${holds ? "" : `\n      ${JSON.stringify(detail)}`}`);
  if (!holds) failed += 1;
};
const play = async (scenario, sandbox, command) => {
  const side = await runSide({ scenario: { ...antigravity, ...scenario }, sandbox, command, upstream: UPSTREAM });
  if (!side.error) return;
  if (existsSync(sandbox.serverLog)) console.error(readFileSync(sandbox.serverLog, "utf8").slice(-3000));
  throw new Error(`${scenario.title}: ${side.error.message}`);
};
/** The profile of the one account, and in it the login of the scripted `agy`. */
const profileOf = (base) => {
  const profiles = join(base, "userdata", "providers", "antigravity");
  return join(profiles, readdirSync(profiles)[0]);
};
const loginOf = (base) => join(profileOf(base), "parity-login");

try {
  const origin = createSandbox(root, "origin", antigravity);
  // Nobody is signed in who has not a login in the profile.
  writeFileSync(join(origin.home, ".parity-agy-conversations"), "");
  const copy = createSandbox(root, "copied", antigravity);
  rmSync(copy.base, { recursive: true });
  copy.env.HOME = origin.home;

  let threadId;
  let report;
  const making = {
    title: "a conversation",
    async run(t) {
      await t.connect();
      const opened = await openThread(t);
      threadId = opened.threadId;
      await sendMessage(t, threadId, "first", "PARITY hello");
      await turnEnds(opened.thread, "completed", 1);
      await sendMessage(t, threadId, "second", "PARITY hello again");
      await turnEnds(opened.thread, "completed", 2);
      await opened.thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
      await t.settle();
      writeFileSync(loginOf(origin.base), "in");
      writeFileSync(join(origin.home, ".parity-agy-signed-out"), "");
      const profile = join(profileOf(origin.base), "antigravity-acp");
      writeFileSync(join(profile, "acp_token.json"), "a-login-that-stays");
      const open = readdirSync(join(profile, "conversations"));
      check("agy has the conversation open", open.some((name) => name.endsWith(".db-wal")), open);
      report = execFileSync(talia, ["import", "--from", origin.base, "--to", copy.base], { encoding: "utf8" });
      console.log(report);
      await opened.thread.close();
    },
  };
  await play(making, origin, `node {upstream}/apps/server/src/bin.ts ${serve}`);
  check("the report asks to sign in again", report.includes("Sign in again in Settings > Providers"), report);
  const copied = join(profileOf(copy.base), "antigravity-acp");
  check("the login stayed", !existsSync(join(copied, "acp_token.json")) && !existsSync(loginOf(copy.base)), copied);

  const words = {};
  const goingOn = {
    title: "going on",
    async run(t) {
      await t.connect();
      const thread = await watchThread(t, threadId);
      const say = async (name, ordinal, status) => {
        await sendMessage(t, threadId, name, "PARITY RECALL it");
        await turnEnds(thread, status, ordinal);
        await t.settle();
        const { value } = await t.call("projection", "orchestration.getThreadProjection", { threadId });
        words[name] = JSON.stringify(value);
      };
      await say("signed-out", 3, "failed");
      writeFileSync(loginOf(copy.base), "in");
      await say("signed-in", 4, "completed");
      await thread.close();
    },
  };
  await play(goingOn, copy, `'${talia}' ${serve}`);
  check("without a login the thread says to sign in", /sign in/i.test(words["signed-out"]), words["signed-out"]);
  check("then the conversation goes on where it was", words["signed-in"].includes("This is prompt 3."), words["signed-in"]);
  const log = readFileSync(copy.claudeLog, "utf8").trim().split("\n").map(JSON.parse);
  const prompts = log.filter((entry) => entry.prompt !== undefined);
  check("its history was not handed over again", prompts.every((entry) => !entry.prompt.includes("PARITY hello")), prompts);
} catch (error) {
  console.error(error);
  failed += 1;
}
console.log(failed === 0 ? "\nall as it should be" : `\n${failed} failed`);
process.exit(failed === 0 ? 0 : 1);

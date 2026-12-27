// Writes expected/guest_share.json: where the web app offers "Share with guest", and the commands
// that stop a share and answer a guest's message, by its own functions.
// Needs `. scripts/upstream-env.sh`, then `node guest_share.mjs`.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const read = (path) => readFileSync(join(process.env.TALIA_UPSTREAM, path), "utf8");
/** From the line that starts with `from` to the first line that is `}` or `});` after it. */
const block = (path, from) => {
  const source = read(path);
  const start = source.indexOf(from);
  if (start < 0) throw new Error(`${from} is gone`);
  const end = /^(\}|\}\);)$/mu.exec(source.slice(start));
  return source.slice(start, start + end.index + end[0].length);
};
const COMMANDS = "packages/client-runtime/src/operations/commands.ts";

const dir = mkdtempSync(join(tmpdir(), "guest-share-"));
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  writeFileSync(join(dir, "rules.ts"), [
    // Effects that end at once, a command that is given back in place of being sent.
    `const run = (steps: any) => { let next = steps.next(); while (!next.done) next = steps.next(next.value); return next.value; };`,
    `const step = (value: any) => ({ value, *[Symbol.iterator]() { return value; }, pipe: (then: any) => then(value) });`,
    `const Effect = { fn: (_: string) => (body: any) => (input: any) => step(run(body(input))), flatMap: (then: any) => then };`,
    `const allocateCommandId = (input: any) => step(input.commandId);`,
    `const dispatch = (command: any) => step(command);`,
    `const MessageId = { make: (id: string) => id };`,
    `const CAPABILITY_LABELS: any = { connect: "Connect" };`,
    `const managedPolicyDeniedMessage = (...said: any[]) => said.join(": ");`,
    block("packages/contracts/src/managedPolicy.ts", "export function managedCapabilityDenial("),
    block("packages/client-runtime/src/state/guestShare.ts", "export function canShareWithGuest("),
    block(COMMANDS, "function simpleThreadCommand("),
    block(COMMANDS, "export const closeGuestShare ="),
    block(COMMANDS, "export const resolveGuestMessage ="),
  ].join("\n"));
  const { canShareWithGuest, closeGuestShare, resolveGuestMessage } = await import(join(dir, "rules.ts"));

  const policies = [
    undefined, {}, { limits: {} }, { limits: { connect: true } }, { limits: { connect: false } },
    { organization: "Example Corp", limits: { connect: false } }, { limits: { linkedEnvironments: false } },
  ];
  const offered = [true, false].flatMap((permitted) => [true, false].flatMap((guestSharingEnabled) =>
    policies.map((managedPolicy) => {
      const config = { settings: { guestSharingEnabled }, ...(managedPolicy && { managedPolicy }) };
      return { permitted, config, offered: canShareWithGuest(permitted, config) };
    })));
  const about = { commandId: "command:1", threadId: "thread:1" };
  const answer = (decision) => resolveGuestMessage({ ...about, guestMessageId: "guest-message:1", decision }).value;
  writeFileSync(new URL("expected/guest_share.json", import.meta.url), `${JSON.stringify({
    offered, close: closeGuestShare(about).value, send: answer("send"), dismiss: answer("dismiss"),
  }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

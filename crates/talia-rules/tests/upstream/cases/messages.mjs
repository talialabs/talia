import { below, chance, contracts, pick } from "../harness.mjs";
import { composer, policy } from "../modules.mjs";


const words = [
  "/compact", "/COMPACT", "/logout", "/Logout", "/goal", "/goal edit", "/goal Clear", "/goal pause",
  "/goal resume", "/goal ship it", "/goals", "/goal\nline one\nline two", "/goal\u00a0x",
  "/context all", "/review-pr", "/mcp:tool a", "/a_b", "/src/a.ts", "/é", "/", "//", "compact",
  "hello", "", "/compact now", "/x\u0085y", "/x\ufeffy",
];
const spaces = ["", "", " ", "\n", "\t", "\u00a0", "\ufeff", "\u0085"];

export default (g) => {
  const texts = [...words];
  while (texts.length < 140) texts.push(`${pick(spaces)}${pick(words)}${pick(spaces)}`);
  const image = { type: "image", id: "attachment-1", name: "a.png", mimeType: "image/png", sizeBytes: 1 };
  for (const text of texts) {
    const attachments = chance(0.15) ? [image] : [];
    const message = { text, attachments };
    const add = (fn, out) => g.add(fn, null, message, out);
    add("is_slash_command", composer.isSlashCommand(message));
    add("is_compaction_command", contracts.isCompactionCommandMessage({ role: "user", ...message }));
    add("is_native_maintenance_command", policy.isNativeMaintenanceCommand(message));
    add("is_provider_sign_out_prompt", policy.isProviderSignOutPrompt(message));
    add("parse_goal_command", contracts.parseGoalCommand(message));
    const more = {
      idleCompaction: pick([undefined, undefined, "onReturn", "beforeCacheExpires"]),
      createdBy: pick(["user", "agent"]),
      creationSource: ["web", "server", "server"][below(3)],
    };
    g.add(
      "idle_compaction_of",
      null,
      { ...message, ...more, idleCompaction: more.idleCompaction ?? null },
      contracts.idleCompactionOf({ role: "user", ...message, ...more }) ?? null,
    );
  }
};

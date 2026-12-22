// Records what upstream makes of an MCP server's question, into
// tests/fixtures/elicitation.json: what a yes sends, and whether the card
// offers to allow it for the session.
import * as fs from "node:fs";
import { adapters, crate, load } from "./upstream.mjs";

const { claudeMcpElicitationAcceptance } = await load(`${adapters}/ClaudeAdapter.ts`);
const { mcpElicitationOffersSessionApproval } = await load(
  "apps/server/src/provider/CodexMcpElicitation.ts",
);

const form = (properties, more = {}) => ({ mode: "form", requestedSchema: { type: "object", properties, ...more } });
const choices = (...values) => form({ answer: { type: "string", enum: values } });
const titled = (...values) =>
  form({ answer: { oneOf: values.map((value) => ({ const: value, title: `${value}!` })) } });

const yes = [
  "once", "accept", "approve", "allow", " Allow ", "APPROVE", "allow once", "allow_once",
  "accept-once-only", "approve this time", "allowthistime", "allow once only", "yes",
  "allow always", "allow for session", "allow twice", "once once", "not allow", "allow\tonce",
];
const session = [
  "session", "acceptForSession", "allow_for_session", "for this session", "this session only",
  "during the whole current session", "session: no", "don't allow for session", "Session unblock",
  "blockSession", "unblockSession", "skip this session", "sessionStorage", "enable_session",
  "session persist", "sessions", "allowSession", "remember (session)", "won’t ask this session",
  "forever this session", "Allow for session 2", "denySession", "ALLOW_SESSION",
];

const cases = [
  form({}),
  { mode: "form", requestedSchema: { type: "object" } },
  { requestedSchema: { type: "object", properties: {} } },
  { mode: "url", url: "https://example.test/sign-in", requestedSchema: { type: "object", properties: {} } },
  { mode: "form" },
  { mode: "form", requestedSchema: {} },
  { mode: "form", requestedSchema: { properties: null } },
  { mode: "form", requestedSchema: { properties: [] } },
  { mode: "form", requestedSchema: { properties: {}, required: null } },
  { mode: "form", requestedSchema: { properties: {}, required: [1] } },
  form({ name: { type: "string" } }),
  form({ name: { type: "string" } }, { required: ["name"] }),
  form({ name: { type: "string", default: "Ann" } }, { required: ["name"] }),
  form({ name: { type: "string", default: "Ann" } }),
  form({ name: { type: 3 } }),
  form({ name: { title: ["x"] } }),
  form({ name: { description: false } }),
  form({ name: { enum: [1, 2] } }),
  form({ name: { enum: ["allow"], enumNames: "Allow" } }),
  form({ name: { oneOf: [{ title: "No const" }] } }),
  form({ name: { oneOf: [{ const: "allow", title: 1 }] } }),
  form({ name: { oneOf: [], enum: ["allow"] } }),
  form({ name: { oneOf: null, enum: ["allow"] } }),
  form({ name: "string" }),
  form({ ok: { type: "boolean" } }),
  form({ ok: { type: "boolean" } }, { required: ["ok"] }),
  form({ persist: { type: "boolean" } }, { required: ["persist"] }),
  form({ Persist: { type: "boolean" } }),
  form({ alwaysAllow: { type: "boolean", default: true } }),
  form({ remember: { type: "boolean", title: "Always allow" } }),
  form({ remember: { type: "boolean", description: "Keep this for the session" } }),
  form({ remember: { type: "boolean", title: "Keep it" } }),
  form({ remember: { type: "string", title: "Always" } }),
  form({ answer: { enum: ["decline", "allow", "approve"] } }, { required: ["answer"] }),
  form({ first: { enum: ["allow"] }, second: { enum: ["accept", "session"] } }),
  form({ answer: { type: "string", enum: ["once", "session", "always"] } }, { required: ["answer"] }),
  choices("deny"),
  choices(),
  ...yes.map((value) => choices(value)),
  ...yes.map((value) => titled(value)),
  ...session.map((value) => choices("allow", value)),
  ...session.slice(0, 4).map((value) => titled(value)),
  { ...choices("allow", "session"), mode: "url", url: "https://example.test" },
];

const recorded = cases.map((request) => ({
  request,
  acceptance: claudeMcpElicitationAcceptance({ serverName: "s", message: "m", ...request }) ?? null,
  session: mcpElicitationOffersSessionApproval({
    mode: request.mode ?? "form",
    requestedSchema: request.requestedSchema,
  }),
}));
fs.writeFileSync(`${crate}tests/fixtures/elicitation.json`, `${JSON.stringify(recorded, null, 1)}\n`);
console.log(`elicitation.json: ${recorded.length} requests`);

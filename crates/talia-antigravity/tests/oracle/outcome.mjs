// Writes tests/fixtures/outcome.json: what upstream says became of a prompt by
// the log of its session. The error texts are those of upstream's own test.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as sqlite from "node:sqlite";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const TestClock = await bare("effect/testing/TestClock");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const Outcome = await load("apps/server/src/provider/acp/AntigravityTurnOutcome.ts");

const session = "e6aba774-5472-4277-b6ee-27b2e05570a7";
const [INPUT, PLANNER, TOOL, ERROR] = [14, 15, 9, 17];

const bytes = (value) => (typeof value === "string" ? Buffer.from(value) : value);
const proto = (text) => {
  const body = Buffer.from(text);
  const length = [];
  for (let rest = body.length; ; rest >>= 7) {
    length.push(rest > 127 ? (rest & 127) | 128 : rest);
    if (rest <= 127) break;
  }
  return Buffer.concat([Buffer.from([0x12, ...length]), body]);
};
const json = (metadata, compact) => {
  const response = {
    error: {
      code: 429,
      details: [
        {
          "@type": "type.googleapis.com/google.rpc.ErrorInfo",
          domain: "cloudcode-pa.googleapis.com",
          metadata,
          reason: "QUOTA_EXHAUSTED",
        },
        { "@type": "type.googleapis.com/google.rpc.RetryInfo", retryDelay: "42s" },
      ],
      message: "Quota exhausted for test model.",
      status: "RESOURCE_EXHAUSTED",
    },
  };
  const body = compact ? JSON.stringify(response) : JSON.stringify(response, null, 2);
  return proto(
    `RESOURCE_EXHAUSTED (code 429): Quota exhausted for test model.\u001aHTTP 429 Too Many Requests\n\n${body}\n`,
  );
};
const verification = (url, compact) => {
  const response = {
    error: {
      code: 403,
      details: [
        { "@type": "type.googleapis.com/google.rpc.Help", links: [] },
        {
          "@type": "type.googleapis.com/google.rpc.ErrorInfo",
          domain: "cloudcode-pa.googleapis.com",
          metadata: { validation_url: url },
          reason: "VALIDATION_REQUIRED",
        },
      ],
      message: "Verify your account to continue.",
      status: "PERMISSION_DENIED",
    },
  };
  const body = compact ? JSON.stringify(response) : JSON.stringify(response, null, 2);
  return proto(
    `Verification Required\u0012PERMISSION_DENIED (code 403): Verify your account to continue.\u001aHTTP 403 Forbidden\n\n${body}\n`,
  );
};

const errors = {
  quota: proto(
    "Error 429, Message: Quota exhausted for test model., Status: RESOURCE_EXHAUSTED, Details: [map[@type:type.googleapis.com/google.rpc.RetryInfo retryDelay:42s] map[@type:type.googleapis.com/google.rpc.ErrorInfo domain:googleapis.com metadata:map[quotaResetDelay:3600s quotaResetTimeStamp:soon] reason:QUOTA_EXHAUSTED]]",
  ),
  rate: proto(
    "Error 429, Message: Resource has been exhausted (e.g. check quota)., Status: RESOURCE_EXHAUSTED, Details: [map[@type:type.googleapis.com/google.rpc.ErrorInfo domain:cloudcode-pa.googleapis.com reason:RATE_LIMIT_EXCEEDED] map[@type:type.googleapis.com/google.rpc.RetryInfo retryDelay:1.5h30m]]",
  ),
  absolute: proto(
    "Error 429, Message: Quota exhausted for test model., Status: RESOURCE_EXHAUSTED, Details: [map[@type:type.googleapis.com/google.rpc.ErrorInfo domain:googleapis.com metadata:map[quotaResetDelay:3600s quotaResetTimeStamp:2026-11-09T01:05:00Z] reason:QUOTA_EXHAUSTED]]",
  ),
  argument: proto(
    "Error 400, Message: Request contains an invalid argument., Status: INVALID_ARGUMENT, Details: []",
  ),
  gateway: Buffer.concat([
    proto(
      "Error 502, Message: Bad Gateway: Failed to connect to backend API, Status: 502 Bad Gateway, Details: []",
    ),
    Buffer.from("\nThe model is currently unreachable."),
  ]),
  two: proto(
    "Error 500, Message: first Error 503, Message: second , Status: UNAVAILABLE, Details: []",
  ),
  empty: proto("Error 500, Message: , Status: INTERNAL"),
  notFound: proto(
    "Error 404, Message: Requested entity was not found., Status: NOT_FOUND, Details: []",
  ),
  statusNotFound: Buffer.concat([
    Buffer.from([0x12, 0x37]),
    Buffer.from(
      'NOT_FOUND (code 404): Requested entity was not found.\u001a\u0080\u0001HTTP 404 Not Found\n\n{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND"}}',
    ),
  ]),
  statusQuota: Buffer.concat([
    Buffer.from([0x12, 0x6e]),
    Buffer.from(
      "RESOURCE_EXHAUSTED (code 429): Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 4m42s.",
    ),
  ]),
  jsonQuota: json({ quotaResetDelay: "3600s", quotaResetTimeStamp: "2026-11-09T01:05:00Z" }, false),
  jsonDelay: json({ quotaResetDelay: "3600s" }, true),
  jsonRetry: json({}, false),
  signature: proto(
    'Error 400, Message: {"type":"error","error":{"type":"invalid_request_error","message":"messages.1.content.0.thinking.signature: Field required"},"request_id":"req_vrtx_test"}, Status: INVALID_ARGUMENT, Details: []',
  ),
  invalidSignature: proto(
    'Error 400, Message: {"type":"error","error":{"type":"invalid_request_error","message":"messages.3.content.0: Invalid `signature` in `thinking` block"}}, Status: INVALID_ARGUMENT, Details: []',
  ),
  media: proto(
    "generating and executing: resolving message[47] media: mediaresolve: request inline media budget exceeded: request media exceeds limit 25165824",
  ),
  banner: Buffer.from(
    'There was a network issue connecting to the server, please try again.\u0012agent executor error: generating and executing: request failed: Post "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse": EOF',
  ),
  requestEof: Buffer.from(
    'API error (attempt 1): request failed: Post "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse": EOF2&419c72e6-5854-4d01-8691-a181bc37a8e0-1',
  ),
  streamEof: Buffer.from(
    "API error (attempt 1): stream reading error: unexpected EOF2'778b0295-6b4e-4b03-b65f-932f3d10dc43-72",
  ),
  idle: Buffer.from(
    "API error (attempt 1): request failed: stream idle timeout (5m0s): context deadline exceeded2(5a73b415-4a99-488e-8134-6f9bbc556d6f-213",
  ),
  notEof: Buffer.from("API error (attempt 1): stream reading error: xEOF"),
  unknown: proto("unexpected planner state transition"),
  notice: Buffer.from(
    "Usage Limit Reached\n\nYou have reached your current quota for this period. Your limit will reset in 1 hour.",
  ),
  verify: verification(
    "https://accounts.google.com/v3/signin/continue?plt=fixture&flowName=GlifWebSignIn",
    false,
  ),
  verifyClassic: verification(
    "https://accounts.google.com/signin/continue?sarp=1&scc=1&plt=fixture",
    true,
  ),
  verifyNoUrl: verification(undefined, false),
  verifyElsewhere: verification(
    "https://accounts.google.com.example.invalid/v3/signin/continue?plt=fixture",
    false,
  ),
};

/** A step: its type, what it holds, and for the newer logs its status and format. */
const input = [INPUT, "Run the fixture."];
const reply = [PLANNER, "FIXTURE_OK"];
const planner = (calls) =>
  Buffer.from([
    0xa2, 0x01, calls ? 9 : 3, 0x0a, 0x01, 0x41, ...(calls ? [0x3a, 0x04, 0x0a, 0x02, 0x63, 0x31] : []),
  ]);
const done = (type, payload, status = 3, format = 0) => [type, payload, status, format];

const cases = [];
for (const [name, error] of Object.entries(errors)) {
  cases.push({ name: `${name} at once`, after: [input, [ERROR, error]] });
  cases.push({ name: `${name} after a reply`, after: [input, reply, [TOOL, "x"], [ERROR, error]] });
}
cases.push(
  { name: "retired relative", after: [input, [ERROR, errors.rate]], retired: true },
  { name: "retired absolute", after: [input, [ERROR, errors.absolute]], retired: true },
  { name: "an earlier error", before: [input, [ERROR, errors.quota]], after: [input, reply] },
  { name: "nothing new", before: [input, [ERROR, errors.quota]], after: [] },
  { name: "refused", after: [], stopReason: "refusal" },
  { name: "refused with an error", after: [input, [ERROR, errors.argument]], stopReason: "refusal" },
  { name: "a reply that is an error's words", after: [[PLANNER, errors.verify]] },
  { name: "the first prompt", fresh: true, after: [input, [ERROR, errors.rate]] },
  { name: "steered", steer: [input, reply], after: [input, [ERROR, errors.notFound]] },
  { name: "steered before any reply", steer: [input], after: [input, [ERROR, errors.notFound]] },
  { name: "steered past an error", steer: [input, reply, [ERROR, errors.notFound]], after: [input, reply] },
  { name: "a complete reply", status: true, after: [done(INPUT, "go"), done(PLANNER, planner(false))], retired: true },
  { name: "a reply with calls", status: true, after: [done(INPUT, "go"), done(PLANNER, planner(true))], retired: true },
  { name: "a reply not done", status: true, after: [done(INPUT, "go"), done(PLANNER, planner(false), 2)], retired: true },
  { name: "another format", status: true, after: [done(PLANNER, planner(false), 3, 1)], retired: true },
  { name: "a steer not read", status: true, steer: [], after: [done(PLANNER, planner(false))], retired: true },
  { name: "a steer read", status: true, steer: [], after: [done(INPUT, "go"), done(PLANNER, planner(false))], retired: true },
  { name: "a complete reply in time", status: true, after: [done(PLANNER, planner(false))] },
);

const run = async (test) => {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "outcome-"));
  const folder = path.join(profile, "antigravity-acp", "conversations");
  fs.mkdirSync(folder, { recursive: true });
  let index = 0;
  const append = (steps) => {
    const database = new sqlite.DatabaseSync(path.join(folder, `${session}.db`));
    const extra = test.status ? "status INTEGER, step_format INTEGER, " : "";
    database.exec(
      `CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER, ${extra}step_payload BLOB)`,
    );
    for (const [type, payload, status = 3, format = 0] of steps) {
      if (test.status) {
        database
          .prepare("INSERT INTO steps VALUES (?, ?, ?, ?, ?)")
          .run(index++, type, status, format, bytes(payload));
      } else {
        database.prepare("INSERT INTO steps VALUES (?, ?, ?)").run(index++, type, bytes(payload));
      }
    }
    database.close();
  };
  if (!test.fresh) append(test.before ?? []);
  const outcome = await Effect.runPromise(
    Effect.gen(function* () {
      const watch = Outcome.watchAntigravityPromptOutcome;
      let turnStart;
      if (test.steer !== undefined) {
        turnStart = yield* watch(profile, session);
        append(test.steer);
      }
      const check = yield* watch(profile, session, turnStart);
      append(test.after);
      return yield* check(
        { stopReason: test.stopReason ?? "end_turn" },
        { retired: test.retired === true },
      );
    }).pipe(Effect.provide(NodeServices.layer), Effect.provide(TestClock.layer())),
  );
  fs.rmSync(profile, { recursive: true, force: true });
  return outcome ?? null;
};

const written = (steps) =>
  steps?.map(([type, payload, ...rest]) => [type, bytes(payload).toString("base64"), ...rest]);
const fixture = [];
for (const test of cases) {
  const outcome = await run(test);
  fixture.push({
    ...test,
    before: written(test.before),
    steer: written(test.steer),
    after: written(test.after),
    outcome,
  });
}
fs.writeFileSync(
  path.join(crate, "tests/fixtures/outcome.json"),
  `${JSON.stringify(fixture, null, 1)}\n`,
);

// Calls upstream's failure.ts on a table of inputs and prints what it returned.
// Regenerate with record.sh in this directory.
//
//   { "fn": "makeProviderFailure", "input": { ... }, "output": { ... }, "known": "..." | null }
//   { "fn": "providerProcessExitGuidance", "input": "..." | null, "output": "..." }
//   { "fn": "makeProviderFailureTurnItem" | "makeProviderRetryTurnItem", "input": { ... }, "output": { ... } }
//
// `input.cause` is a plain object with upstream's field names, which is what
// upstream's walk reads from an error. Errors that upstream knows by name stand
// for the one `UserFacing` type here (`ProviderSetupError` is one of them).
//
// Left out: words that touch U+017F or U+212A, which JavaScript counts as word
// characters when a pattern ignores case.
import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";

import { OrchestrationV2TurnItem } from "@t3tools/contracts";
import * as Failure from "../../packages/provider-core/src/server/failure.ts";

const cases = [];

const failure = (input) => {
  cases.push({
    fn: "makeProviderFailure",
    input,
    output: Failure.makeProviderFailure(input),
    known: Failure.knownProviderFailureMessage(input.cause) ?? null,
  });
};

// --- Redaction and the request-too-large rule: `message` and `code` ---------

const NEL = "\u0085"; // whitespace to Rust's \s, not to JavaScript's
const BOM = "\ufeff"; // whitespace to JavaScript's \s, not to Rust's

const texts = [
  "Provider turn failed.",
  "plain text stays as it is",
  "",
  "   ",
  "\t padded \n",
  `${BOM}bom padded${BOM}`,
  `${NEL}nel padded${NEL}`,
  "\u00a0nbsp\u3000",
  "bell\u0007 nul\u0000 esc\u001b del\u007f vt\u000b ff\u000c tab\t lf\n cr\r c1\u0085 end",
  "\u0001\u0002",
  // URLs
  "see https://example.com/path?token=abc#frag for details",
  "see http://user:pass@example.com:8080/a/b?x=1.",
  "(https://example.com/a?b=c), then https://example.org/x;y?z!",
  "https://example.com",
  "https://example.com/?",
  "https://EXAMPLE.com/A%20b/../c?q#h",
  "HTTPS://Example.COM/Path?q=1",
  "xhttps://example.com/?q=1",
  "_https://example.com/?q=1",
  "9https://example.com/?q=1",
  "éhttps://example.com/?q=1",
  "-https://example.com/?q=1",
  "https://example.com/a https://example.com/b?c=d",
  'href="https://example.com/a?b=c">https://example.com/d?e=f<',
  "https://",
  "https://?x",
  "https:// space",
  "https://exa mple.com/",
  "https://[::1]:3000/x?y",
  "https://[bad/x?y",
  "http://example.com:99999/x",
  "https://example.com/日本語?クエリ=1",
  "https://münchen.example/ü?ä",
  "https://example.com/a).",
  "https://example.com/a?b=c)!?",
  "https://user@example.com/",
  "https://:pass@example.com/",
  "http://example.com:80/default-port",
  "https://example.com:443/default-port",
  "https://example.com/a\\b",
  "https://example.com//double//slash",
  "https://example.com/%zz",
  "https://1.2.3.4/x",
  "https://0x7f.1/x",
  "https://example.com./x",
  "ftp://example.com/?secret=1 is not matched as a URL",
  "wss://example.com/?token=abc",
  // Authorization schemes
  "Authorization: Bearer abc.def.ghi",
  "bearer abc, basic dXNlcjpwYXNz; done",
  "BEARER\tabc",
  "Bearer\u00a0abc",
  `Bearer${NEL}abc`,
  `Bearer${BOM}abc`,
  "Bearer",
  "Bearer ",
  "Bearer ,",
  "xBearer abc",
  "éBasic abc",
  "Bearer Bearer abc",
  "Basic abc Basic def",
  "Basically fine",
  "Basic  two  spaces",
  // Quoted credential keys
  '{"api_key": "abc123", "other": "kept"}',
  "{'access-token' : 'abc'}",
  '{"x-api-key":"abc","my_password": "p w","SECRET":""}',
  '{"token": "a\'b"}',
  '{"tokens": "abc"}',
  '{"auth token": "abc"}',
  '{"apikey": "abc", "accesstoken": "def", "credentials": "ghi"}',
  '{"é-token": "abc"}',
  '{"token":\n"abc"}',
  '{"token": 12345}',
  '{"token": null, "password": true}',
  // Credential keys with a value
  "token=abc123",
  "token = abc123, next",
  "my-token: abc; rest",
  "password:hunter2",
  'password="hunter 2" kept',
  "password='hunter 2' kept",
  'password="unterminated kept',
  "API_KEY=abc API-KEY=def apikey=ghi",
  "access_token=abc&refresh_token=def",
  "secrets: abc",
  "secret_value: abc",
  "x-secret: abc",
  "authorization: abc",
  "Authorization: Basic abc",
  "credential: abc credentials: def",
  "tokenizer: abc",
  "é-token=abc",
  "éetoken=abc",
  "token=abc token=def",
  'token="a"password=b',
  "token=a,password=b;secret=c",
  "token:",
  "token=",
  "token= ",
  "token=,",
  "a token: abc",
  "a.token: abc",
  "a/token=abc",
  "token\u00a0=\u00a0abc",
  `token${NEL}=${NEL}abc`,
  `token${BOM}=${BOM}abc`,
  "the password is hunter2",
  // sk- keys
  "key sk-abcdefghijklmnop1234 used",
  "sk-short",
  "sk-abcdefghijklmnop",
  "sk-abcdefghijklmno",
  "xsk-abcdefghijklmnop1234",
  "ésk-abcdefghijklmnop1234",
  "SK-abcdefghijklmnop1234",
  "sk-abcdefghijklmnop1234é",
  "sk-abcdefghijklmnop1234-",
  "sk-abcdefghijklmnop12-!",
  "sk-ant-api03-abcdefghijklmnop_qrstuv-wxyz",
  "-sk-abcdefghijklmnop1234",
  // Request too large
  "413",
  "413 Request Entity Too Large",
  "  413: too big",
  "API Error: 413 <html>",
  "api error 413",
  "Error:413",
  "HTTP 413",
  "http\t:\t413",
  "status: 413",
  "Status 4130",
  "status 413a",
  "status 413_",
  "status 413é",
  "status 413-",
  "status code 413",
  "got 413",
  `${BOM}413`,
  `${NEL}413`,
  "Request Entity Too Large",
  "the Payload Too Large error",
  "Content Too Large",
  "content too large",
  "xContent Too Large",
  "éContent Too Large",
  "Content Too Larger",
  "Content Too Largeé",
  "Entity Too Large",
  // Astral characters
  "emoji 😀 token=😀😀 kept",
  "𝒳https://example.com/?q=1",
];

for (const text of texts) {
  failure({ message: text });
  failure({ code: text });
}
failure({ message: "status 413", retryable: true, class: "provider_error" });
failure({ message: "Payload Too Large", retryable: null });
failure({ message: "fine", code: "413" });

// Bounding: 4,096 UTF-16 code units for a message, 128 for a code.
const bounded = (length, tail) => "a".repeat(length - tail.length) + tail;
for (const [name, max] of [
  ["message", 4096],
  ["code", 128],
]) {
  for (const tail of ["b", "😀", "😀ab", " x"]) {
    for (const delta of name === "message" ? [1] : [-1, 0, 1, 2, 3]) {
      failure({ [name]: bounded(max + delta, tail) });
    }
  }
  failure({ [name]: `${"token=".padStart(max - 3, "d")}secret-value` });
}

// --- class, retryable, resetAt, verificationUrl ---------------------------

const classes = [
  "usage_limit",
  "provider_error",
  "transport_error",
  "permission_error",
  "validation_error",
  "unknown",
];
for (const failureClass of classes) {
  for (const retryable of [undefined, null, true, false]) {
    failure({ class: failureClass, ...(retryable === undefined ? {} : { retryable }) });
  }
  failure({ class: failureClass, resetAt: "2026-07-01T12:30:00.000Z" });
}
// Only forms that do not depend on the machine's time zone.
for (const resetAt of [
  "2026-07-01T12:30:00.000Z",
  "2026-07-01T12:30:00Z",
  "2026-07-01T12:30Z",
  "2026-07-01T12:30:00.5Z",
  "2026-07-01T12:30:00.123456Z",
  "2026-07-01T12:30:00+02:00",
  "2026-07-01T12:30:00.250-07:30",
  "2026-07-01",
  "1970-01-01T00:00:00.000Z",
  "2026-02-30T00:00:00Z",
  "2026-13-01T00:00:00Z",
  "not a date",
  "",
  null,
]) {
  failure({ class: "usage_limit", resetAt });
  failure({ resetAt });
}

const verificationUrls = [
  "https://accounts.google.com/signin/continue?sarp=1&scc=1&plt=abc",
  "https://accounts.google.com/v3/signin/continue?x",
  "  https://accounts.google.com/signin/continue?x  ",
  "https://accounts.google.com/signin/continue?",
  "https://accounts.google.com/signin/continue",
  "https://accounts.google.com/v2/signin/continue?x",
  "http://accounts.google.com/signin/continue?x",
  "https://accounts.google.com.evil.example/signin/continue?x",
  "https://accounts.google.com/signin/continue?x#frag",
  "https://accounts.google.com/signin/continue?x y",
  "https://accounts.google.com/signin/continue?x\\y",
  "https://accounts.google.com/signin/continue?x\u0007y",
  `https://accounts.google.com/signin/continue?x${NEL}y`,
  `https://accounts.google.com/signin/continue?x${BOM}y`,
  "https://accounts.google.com/signin/continue?x\u00a0y",
  "https://accounts.google.com/signin/continue?é😀",
  `https://accounts.google.com/signin/continue?${"q".repeat(4096 - 47)}`,
  `https://accounts.google.com/signin/continue?${"q".repeat(4096 - 46)}`,
  "",
  "   ",
];
for (const verificationUrl of verificationUrls) {
  failure({ verificationUrl });
  failure({ class: "permission_error", message: "Verify your account.", verificationUrl });
}

// --- Causes -----------------------------------------------------------------

const categories = [
  "ProviderAdapterTurnStartError",
  "ProviderAdapterEventStreamError",
  "ProviderAdapterOpenSessionError",
  "ProviderAdapterResumeThreadError",
];
const knownTags = ["ProviderSetupError", "ProviderAdapterThreadInUseError"];

// Every way a cause is placed: on its own, under each provider wrapper, under
// two wrappers, and under wrappers upstream does not name.
const placements = (inner) => [
  inner,
  ...categories.map((tag) => ({ _tag: tag, message: "wrapper text", cause: inner })),
  {
    _tag: "ProviderAdapterTurnStartError",
    cause: { _tag: "ProviderAdapterEventStreamError", cause: inner },
  },
  { _tag: "SomethingElse", message: "outer", cause: { message: "plain error", cause: inner } },
  {
    _tag: "ProviderAdapterOpenSessionError",
    cause: { _tag: "ProviderAdapterProtocolError", reason: "previous_turn_active", cause: inner },
  },
];

const inners = [
  ...knownTags.map((tag) => ({ _tag: tag, message: `${tag} says token=abc123` })),
  { _tag: "ProviderSetupError", message: "" },
  { _tag: "ProviderSetupError", message: "status 413" },
  // Process exits
  ...["CodexAppServerProcessExitedError"].flatMap((tag) => [
    { _tag: tag },
    { _tag: tag, code: 0 },
    { _tag: tag, code: 1, stderr: "boom token=abc" },
    { _tag: tag, code: -1 },
    { _tag: tag, code: 137, signal: null },
    { _tag: tag, code: null },
    { _tag: tag, signal: "SIGKILL" },
    { _tag: tag, signal: "SIGTERM", code: 143 },
    { _tag: tag, signal: "SIGRTMIN1" },
    { _tag: tag, signal: "SIG" },
    { _tag: tag, signal: "sigkill", code: 9 },
    { _tag: tag, signal: "SIGKILL\n", code: 9 },
    { _tag: tag, signal: "SIGABCDEFGHIJKLMNOPQ", code: 9 },
    { _tag: tag, signal: "SIGABCDEFGHIJKLMNOP" },
    { _tag: tag, code: 1, stderr: "Error: EPERM: operation not permitted, open '/x'" },
    { _tag: tag, code: 1, stderr: "zsh: Operation not permitted" },
    { _tag: tag, code: 1, stderr: "operation not permitted" },
    { _tag: tag, code: 1, stderr: "xEPERM" },
    { _tag: tag, code: 1, stderr: "EPERMISSION" },
    { _tag: tag, code: 1, stderr: "éEPERMé" },
    { _tag: tag, code: 1, stderr: null },
  ]),
  // Protocol errors and their typed reason
  { _tag: "ProviderAdapterProtocolError", reason: "previous_turn_active", detail: "d" },
  { _tag: "ProviderAdapterProtocolError", reason: "attachment_unreadable", detail: "d" },
  { _tag: "ProviderAdapterProtocolError", reason: "unknown_reason", detail: "d" },
  { _tag: "ProviderAdapterProtocolError", detail: "d" },
  {
    _tag: "ProviderAdapterProtocolError",
    reason: "attachment_unreadable",
    cause: { _tag: "ProviderAdapterProtocolError", reason: "previous_turn_active" },
  },
  {
    _tag: "ProviderAdapterProtocolError",
    reason: "attachment_unreadable",
    cause: {
      _tag: "ProviderAdapterResumeThreadError",
      cause: { _tag: "ProviderAdapterProtocolError", reason: "previous_turn_active" },
    },
  },
  { message: "a plain error with token=abc" },
  // An ACP agent's process exit and its errors. Its output never shows.
  { _tag: "AcpProcessExitedError", code: 1, stderr: "Authorization: Bearer abc sk-abcdefghijklmnop1234" },
  { _tag: "AcpProcessExitedError", code: 1, stderr: "Error: EPERM: operation not permitted" },
  { _tag: "AcpProcessExitedError", signal: "SIGKILL", stderr: "the agent's secret" },
  { _tag: "AcpProcessExitedError" },
  { _tag: "AcpRequestError", code: -32000, message: "agent's own words token=abc123" },
  { _tag: "AcpRequestError", code: -32603, message: "agent's own words" },
  // The errors of a change of agent, and a compaction nobody can do.
  { _tag: "ContextHandoffBudgetError" },
  { _tag: "ContextHandoffBackgroundWorkError" },
  { _tag: "ContextHandoffDeliveryUncertainError" },
  {
    _tag: "ProviderCompactionUnsupportedError",
    message:
      "This provider does not support /compact. Start a new thread to continue with a fresh context.",
  },
];

for (const inner of inners) {
  for (const cause of placements(inner)) {
    failure({ cause });
  }
}

// A caller's message, class and code go in front of anything from the cause.
const exited = { _tag: "CodexAppServerProcessExitedError", code: 0 };
failure({ cause: exited, message: "caller's text" });
failure({ cause: exited, message: "" });
failure({ cause: exited, message: "   " });
failure({ cause: exited, message: "status 413" });
failure({
  cause: { _tag: "ProviderAdapterEventStreamError", cause: exited },
  class: "transport_error",
  retryable: true,
});

// The walk looks at 16 links.
const nested = (depth, innermost) => {
  let cause = innermost;
  for (let index = 0; index < depth; index++) cause = { _tag: `Wrapper${index}`, cause };
  return cause;
};
for (const depth of [0, 1, 14, 15, 16]) {
  failure({ cause: nested(depth, { _tag: "ProviderSetupError", message: `at depth ${depth}` }) });
  failure({ cause: nested(depth, { _tag: "ProviderAdapterTurnStartError" }) });
  failure({
    cause: {
      _tag: "ProviderAdapterOpenSessionError",
      cause: nested(depth, { _tag: "ProviderAdapterProtocolError", reason: "previous_turn_active" }),
    },
  });
}

// --- providerProcessExitGuidance --------------------------------------------

for (const input of [
  null,
  "",
  "EPERM",
  "Error: EPERM: operation not permitted",
  "Operation not permitted",
  "operation not permitted",
  "an EPERM!",
  "EPERM_",
  "_EPERM",
  "9EPERM",
  "-EPERM-",
  "éEPERM",
  "eperm",
  "line one\nEPERM\nline three",
]) {
  cases.push({
    fn: "providerProcessExitGuidance",
    input,
    output: Failure.providerProcessExitGuidance(input),
  });
}

// --- The turn items -----------------------------------------------------------

const encodeItem = Schema.encodeUnknownSync(Schema.toCodecJson(OrchestrationV2TurnItem));
const at = (iso) => DateTime.makeUnsafe(iso);

const failures = [
  Failure.makeProviderFailure({ message: "It broke." }),
  Failure.makeProviderFailure({
    class: "usage_limit",
    message: "You have hit your limit.",
    resetAt: "2026-07-01T12:30:00.000Z",
    retryable: false,
  }),
  Failure.makeProviderFailure({ class: "transport_error", code: "ECONNRESET", retryable: true }),
];
const retries = [
  { attempt: 1, maxAttempts: 5, retryDelayMs: 1500 },
  { attempt: 3, maxAttempts: null, retryDelayMs: null },
];
const base = {
  driver: "codex",
  threadId: "thread:one",
  providerThreadId: "provider-thread:codex:native:abc",
  providerTurnId: "provider-turn:codex:native:turn/1 a",
  itemOrdinal: 7,
};
const scopes = [
  { runId: null, nodeId: null },
  { runId: "run:thread%3Aone:ordinal:1", nodeId: "node:run%3Athread%253Aone%3Aordinal%3A1:root" },
];

for (const itemFailure of failures) {
  for (const scope of scopes) {
    const variants = [
      {},
      { id: "turn-item:custom" },
      { retry: retries[0] },
      { retry: retries[1], retryStartedAt: "2026-01-02T03:04:00.000Z" },
      { retryStartedAt: "2026-01-02T03:04:00.000Z" },
    ];
    for (const variant of variants) {
      const input = {
        ...base,
        ...scope,
        failure: itemFailure,
        occurredAt: "2026-01-02T03:04:05.678Z",
        ...variant,
      };
      cases.push({
        fn: "makeProviderFailureTurnItem",
        input,
        output: encodeItem(
          Failure.makeProviderFailureTurnItem({
            ...input,
            occurredAt: at(input.occurredAt),
            ...(input.retryStartedAt === undefined
              ? {}
              : { retryStartedAt: at(input.retryStartedAt) }),
          }),
        ),
      });
    }
    for (const status of ["running", "completed", "failed", "interrupted", "cancelled"]) {
      for (const retry of retries) {
        for (const variant of [{}, { id: "turn-item:custom" }]) {
          const input = {
            ...base,
            ...scope,
            failure: itemFailure,
            retry,
            status,
            startedAt: "2026-01-02T03:04:00.000Z",
            updatedAt: "2026-01-02T03:04:05.678Z",
            ...variant,
          };
          cases.push({
            fn: "makeProviderRetryTurnItem",
            input,
            output: encodeItem(
              Failure.makeProviderRetryTurnItem({
                ...input,
                startedAt: at(input.startedAt),
                updatedAt: at(input.updatedAt),
              }),
            ),
          });
        }
      }
    }
  }
}

console.log(`[\n${cases.map((entry) => JSON.stringify(entry)).join(",\n")}\n]`);

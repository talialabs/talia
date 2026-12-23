// Runs short commands through upstream's client terminals and writes down every
// answer. A step is `[operation, params]`: the methods of the protocol, `until`
// (waits for that output), `snapshot` and `line` (what a tool call shows).
import { writeFileSync } from "node:fs";
import * as nodePath from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Result = await bare("effect/Result");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const { makeAcpClientTerminals } = await load(
  "packages/provider-acp/src/server/clientTerminals.ts",
);

const environment = {
  PATH: "/usr/bin:/bin",
  KEPT: "kept",
  OVER: "base",
  T3_ACP_MCP_AUTHORIZATION: "another thread's",
  t3_Acp_Mcp_Endpoint: "another thread's",
  T3CODE_THREAD_ID: "another-thread",
};
const own = { T3_ACP_MCP_NODE: "node of the thread", T3CODE_THREAD_ID: "thread", OVER: "own" };
const s = { sessionId: "known" };
const one = { ...s, terminalId: "t3-term-1" };
const show = 'printf "%s|" "$KEPT" "$OVER" "$T3_ACP_MCP_AUTHORIZATION" "$t3_Acp_Mcp_Endpoint" "$T3CODE_THREAD_ID" "$T3_ACP_MCP_NODE"';
const ran = (params, id = 1, session = s.sessionId) => {
  const it = { sessionId: session, terminalId: `t3-term-${id}` };
  return [
    ["create", { sessionId: session, ...params }],
    ["wait_for_exit", it],
    ["output", it],
  ];
};
const bytes = (text, limit) => ran({ command: `printf '${text}'`, outputByteLimit: limit });
const cases = {
  "a shell command": ran({ command: "echo hello | tr a-z A-Z; exit 3" }),
  "no shell where there are arguments": ran({ command: "echo", args: ["$HOME", "a  b"] }),
  "a shell command where shells are not for it": {
    shellCommands: false,
    steps: [...ran({ command: "echo hello" }), ...ran({ command: "pwd", args: [] })],
  },
  "a program that is not there": [["create", { ...s, command: "no-such-program", args: ["x"] }]],
  "a shell command that is not there": [
    ["create", { ...s, command: "no-such-program" }],
    ["wait_for_exit", one],
  ],
  "a folder that is not there": [["create", { ...s, command: "true", cwd: "/no/such/folder" }]],
  "an empty command": [["create", { ...s, command: "" }]],
  "its own folder": ran({ command: "pwd", cwd: "/usr" }),
  "errors beside the output": ran({ command: "echo one; sleep 0.2; echo two >&2" }),
  "a signal of its own": ran({ command: "kill -9 $$" }),
  "the variables of a thread": ran({ command: show }),
  "the variables of an unknown session": ran({ command: show }, 1, "unknown"),
  "variables of the request": ran({
    command: show,
    env: [
      { name: "OVER", value: "first" },
      { name: "OVER", value: "request" },
      { name: "T3CODE_THREAD_ID", value: "asked" },
    ],
  }),
  "all of the output": bytes("0123456789", 10),
  "the end of the output": bytes("0123456789", 4),
  "no output": bytes("0123456789", 0),
  "cut in a character": bytes("a\\303\\251\\342\\202\\254z", 3),
  "cut at a character": bytes("a\\303\\251\\342\\202\\254z", 4),
  "bytes that are no text": bytes("a\\377b\\342\\202c\\360\\237\\230", 100),
  "a byte order mark": bytes("\\357\\273\\277text", 100),
  "a limit of nothing": ran({ command: "echo x", outputByteLimit: null, env: null, cwd: null, args: null }),
  "ended by kill": [
    ["create", { ...s, command: "echo ready; exec sleep 100" }],
    ["until", { ...one, text: "ready" }],
    ["output", one],
    ["kill", one],
    ["wait_for_exit", one],
    ["kill", one],
    ["output", one],
    ["release", one],
    ["output", one],
    ["wait_for_exit", one],
    ["kill", one],
    ["release", one],
    ["snapshot", one],
    ["line", one],
  ],
  "a command that answers kill": [
    ["create", { ...s, command: "exec 2>/dev/null; trap 'echo bye; exit 7' TERM; echo ready; while :; do sleep 0.1; done" }],
    ["until", { ...one, text: "ready" }],
    ["kill", one],
    ["wait_for_exit", one],
    ["output", one],
  ],
  "something left in the background": [
    ...ran({ command: "sleep 100 & echo done" }),
    ["release", one],
  ],
  "a terminal of another session": [
    ["create", { ...s, command: "echo", args: ["mine"] }],
    ["wait_for_exit", one],
    ...["output", "wait_for_exit", "kill", "release", "snapshot"].map((it) => [
      it,
      { ...one, sessionId: "other" },
    ]),
    ["snapshot", one],
    ["line", one],
  ],
  "too many at once": [
    ...Array.from({ length: 17 }, () => ["create", { ...s, command: "exec sleep 100" }]),
    ["release", one],
    ["create", { ...s, command: "exec sleep 100" }],
  ],
  "too many unreleased": [
    ...Array.from({ length: 64 }, (_, at) => ran({ command: "true" }, at + 1).slice(0, 2)).flat(),
    ["create", { ...s, command: "true" }],
    ["release", one],
    ["create", { ...s, command: "true" }],
  ],
  "the outputs that are kept": [
    ...Array.from({ length: 34 }, (_, at) => [
      ...ran({ command: `echo ${at + 1}` }, at + 1),
      ["release", { ...s, terminalId: `t3-term-${at + 1}` }],
    ]).flat(),
    ...[1, 2, 3, 34].map((at) => ["snapshot", { ...s, terminalId: `t3-term-${at}` }]),
  ],
};

const operations = (terminals) => ({
  create: terminals.create,
  output: terminals.output,
  wait_for_exit: terminals.waitForExit,
  kill: terminals.kill,
  release: terminals.release,
  snapshot: (it) =>
    Effect.sync(() => terminals.readOutputSnapshot(it.sessionId, it.terminalId)?.output ?? null),
  line: (it) => Effect.sync(() => terminals.readCommandLine(it.terminalId) ?? null),
  until: ({ text, ...it }) =>
    Effect.gen(function* () {
      while (!terminals.readOutputSnapshot(it.sessionId, it.terminalId).output.includes(text)) {
        yield* Effect.sleep("10 millis");
      }
      return null;
    }),
});

const recorded = [];
for (const [name, given] of Object.entries(cases)) {
  const { shellCommands = true, steps } = Array.isArray(given) ? { steps: given } : given;
  const answers = await Effect.runPromise(
    Effect.gen(function* () {
      const terminals = yield* makeAcpClientTerminals({
        defaultCwd: "/",
        shellCommands,
        environment,
        environmentForSession: (session) => (session === "known" ? own : undefined),
      });
      const run = operations(terminals);
      const answers = [];
      for (const [operation, params] of steps) {
        const answer = yield* Effect.result(run[operation](params));
        answers.push(
          Result.isSuccess(answer)
            ? { result: answer.success }
            : { error: { code: answer.failure.code, message: answer.failure.errorMessage ?? answer.failure.message } },
        );
      }
      yield* terminals.disposeAll;
      return answers;
    }).pipe(Effect.provide(NodeServices.layer)),
  );
  recorded.push({
    name,
    shellCommands,
    steps: steps.map(([operation, params], at) => ({ operation, params, ...answers[at] })),
  });
}
writeFileSync(
  nodePath.join(crate, "tests/fixtures/terminals.json"),
  `${JSON.stringify({ environment, own, cases: recorded }, null, 1)}\n`,
);
process.exit(0);

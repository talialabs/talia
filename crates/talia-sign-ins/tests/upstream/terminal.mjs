// Drives upstream's own `auth.ts` of the ACP Registry through sign-ins by a
// terminal, with a scripted agent and terminal, and writes down what two
// clients saw and what the terminal was asked. Run by regenerate.sh.
//
// `tests/it/terminal.rs` runs the same sign-ins in real processes, and
// `src/terminal.rs` the same output. What the terminal prints here is what a
// real one delivers when `tests/it/agent.sh` runs in it.
import * as NodeFS from "node:fs";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { ProviderInstanceId } from "@t3tools/contracts";
import * as PtyAdapter from "@t3tools/shared/PtyAdapter";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";

import * as Support from "./src/server/AcpRegistrySupport.ts";
import { makeAcpRegistryAuth } from "./src/server/auth.ts";

const [out] = process.argv.slice(2);
const instanceId = ProviderInstanceId.make("made-up");
const authMethods = [
  ["word", "Log in"],
  ["bytes", "Press keys"],
  ["wait", "Wait"],
  ["deaf", "Never read"],
].map(([id, name]) => ({ id, name, type: "terminal", args: ["login"], env: { ASK: id } }));

const settled = Effect.promise(async () => {
  for (let turn = 0; turn < 50; turn++) await new Promise((done) => setImmediate(done));
});

/** A state without what differs from run to run. */
const comparable = (state) => {
  const { methods: _, ...rest } = state;
  for (const key of ["flowId", "expiresAt", "instanceId"]) if (rest[key] !== null) rest[key] = "set";
  return structuredClone(rest);
};

/** One sign-in by `word`; `drive` plays the person and the command. */
const run = (drive) =>
  Effect.gen(function* () {
    const terminal = { writes: [], resizes: [] };
    const pty = {
      spawn: (input) =>
        Effect.sync(() => {
          const data = new Set();
          const exit = new Set();
          terminal.spawned = input;
          terminal.print = (text) => data.forEach((heard) => heard(text));
          terminal.exit = (exitCode) => exit.forEach((heard) => heard({ exitCode, signal: 0 }));
          return {
            pid: 1,
            write: (written) => void terminal.writes.push(String(written)),
            resize: (cols, rows) => void terminal.resizes.push([cols, rows]),
            kill: () => {},
            onData: (heard) => (data.add(heard), () => data.delete(heard)),
            onExit: (heard) => (exit.add(heard), () => exit.delete(heard)),
          };
        }),
    };
    const catalog = {
      inspect: () => Effect.succeed({ status: "ready", version: null }),
      resolve: (_settings, cwd) =>
        Effect.succeed({
          spawn: { command: "agent", args: ["acp"], env: { FROM_INSTANCE: "yes" }, cwd },
        }),
    };
    const controller = yield* makeAcpRegistryAuth({
      instanceId,
      settings: { enabled: true, source: "local", agentId: "", authMethodId: "" },
      cwd: "/made-up",
      environment: { HOME: "/made-up" },
      onChanged: () => Effect.void,
      makeRuntime: () =>
        Effect.succeed({
          initialize: () => Effect.succeed({ authMethods }),
          start: () => Effect.void,
          authenticate: () => Effect.die("a terminal method is not sent to the agent"),
          handleElicitation: () => Effect.void,
          logout: Effect.void,
        }),
    }).pipe(
      Effect.provideService(Support.AcpRegistryCatalog, catalog),
      Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, {}),
      Effect.provideService(PtyAdapter.PtyAdapter, pty),
    );
    const heard = { own: [], other: [] };
    for (const client of ["own", "other"]) {
      yield* controller.subscribe(client).pipe(
        Stream.runForEach((state) => Effect.sync(() => void heard[client].push(state))),
        Effect.forkScoped,
      );
    }
    yield* settled;
    const { flowId } = yield* controller.start("own", Effect.void, "word");
    yield* settled;
    const respond = (data, size) =>
      controller
        .respond("own", {
          instanceId,
          flowId,
          interactionId: "terminal",
          response: { type: "terminal", data, ...(size ? { size } : {}) },
        })
        .pipe(Effect.andThen(settled));
    return yield* drive({ terminal, heard, respond });
  }).pipe(Effect.scoped, Effect.provide(NodeCrypto.layer), Effect.runPromise);

const word = (typed, printed, code, size) =>
  run(({ terminal, heard, respond }) =>
    Effect.gen(function* () {
      terminal.print("Word: ");
      yield* settled;
      const asked = comparable(heard.own.at(-1));
      const other = comparable(heard.other.at(-1));
      const methods = heard.own.at(-1).methods;
      if (size) yield* respond("", size);
      yield* respond(typed);
      terminal.print(printed);
      yield* settled;
      const output = heard.own.at(-1).interaction.output;
      terminal.exit(code);
      yield* settled;
      const after = heard.own.map(comparable);
      const { shell, args, cols, rows, env } = terminal.spawned;
      return {
        methods,
        asked,
        other,
        output,
        checking: after.findLast((state) => state.phase === "verifying"),
        done: after.at(-1),
        spawned: { shell, args, cols, rows, env },
        writes: terminal.writes,
        resizes: terminal.resizes,
      };
    }),
  );

const right = await word("swordfish\r", "\r\nsize: 30 100\r\nSigned in.\r\n", 0, {
  cols: 100,
  rows: 30,
});
const wrong = await word("trout\r", "\r\nsize: 24 80\r\nThat is not the word.\r\n", 3);

// What is kept of the output and said of a command that failed. A chunk is
// `[text, how often]`.
const cases = {
  "nothing at all": [],
  "a line": [["No such account.\r\n", 1]],
  "more lines than are told": [["one\ntwo\nthree\n\n  \nfour\nfive\nsix\n", 1]],
  "lines that are drawn again": [["0%\r50%\r100%\r\nfailed\r\n", 1]],
  colours: [["\u001b[31mred\u001b[0m \u001b]8;;https://example.invalid\u0007link\u001b]8;;\u0007\r\n", 1]],
  "in pieces": [
    ["Pass", 1],
    ["word: \r\nWro", 1],
    ["ng.\r\n", 1],
  ],
  "a long line": [["a", 700]],
  "a long line of wide characters": [["🔑", 300]],
  "more than is shown": [
    ["start\n", 1],
    ["0123456789\n", 3000],
  ],
  "a character across the start of what is shown": [
    ["🔑", 1],
    ["b", 16383],
  ],
  "a character across the start of one chunk": [["🔑" + "c".repeat(16383), 1]],
  "a character across the start of what is read": [["🔑" + "d".repeat(4095), 1]],
};

// Upstream cuts between UTF-16 units and keeps half a character, which the
// native client cannot read. talia cuts one unit later, and counts it so.
const half = /^[\udc00-\udfff]/;
const lone = /(?<![\ud800-\udbff])[\udc00-\udfff]/g;

const screens = [];
for (const [name, chunks] of Object.entries(cases)) {
  screens.push(
    await run(({ terminal, heard }) =>
      Effect.gen(function* () {
        const shown = [];
        let dropped = 0;
        for (const [text, times] of chunks) {
          const data = text.repeat(times);
          terminal.print(data);
          yield* settled;
          const { output, outputOffset } = heard.own.at(-1).interaction;
          if (half.test(data.slice(-16384))) dropped += 1;
          const whole = output.replace(half, "");
          shown.push({
            outputOffset: outputOffset - dropped,
            length: whole.length,
            end: whole.slice(-100),
          });
        }
        terminal.exit(1);
        yield* settled;
        const detail = heard.own.at(-1).message.replace(lone, "");
        return { name, chunks, shown, detail };
      }),
    ),
  );
}

NodeFS.writeFileSync(out, `${JSON.stringify({ right, wrong: wrong.done, screens }, null, 1)}\n`);

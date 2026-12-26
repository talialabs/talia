// What upstream's `DesktopBrowserChannel` makes of a fixed run of what the
// desktop app says and the server asks. `tests/it/desktop.rs` does the same.
import { writeFileSync } from "node:fs";
import * as path from "node:path";

import { load } from "./resolve.ts";

const Effect = await import("effect/Effect");
const Exit = await import("effect/Exit");
const Queue = await import("effect/Queue");
const Scope = await import("effect/Scope");
const Stream = await import("effect/Stream");
const TestClock = await import("effect/testing/TestClock");
const Channel = await load("apps/server/src/preview/DesktopBrowserChannel.ts");

const a = { threadId: "thread-1", tabId: "tab-a" };
const b = { threadId: "thread-1", tabId: "tab-b" };
const c = { threadId: "thread-2", tabId: "tab-a" };
const keys: Record<string, { threadId: string; tabId: string }> = { a, b, c };
const say = (event: unknown) => ({ do: "say", text: JSON.stringify(event) });

const steps: Array<any> = [
  say({ type: "attached", ...a }),
  say({ type: "shown", ...a, shown: false }),
  say({ type: "shown", ...b, shown: false }),
  { do: "await", what: "shown", key: "a", ms: 5000 },
  { do: "await", what: "shown", key: "c", ms: 5000 },
  say({ type: "shown", ...a, shown: true }),
  { do: "await", what: "attached", key: "a", ms: 5000 },
  { do: "await", what: "attached", key: "b", ms: 5000 },
  { do: "await", what: "attached", key: "b", ms: 2000 },
  { do: "advance", ms: 1999 },
  { do: "advance", ms: 1 },
  say({ type: "attached", ...c }),
  say({ type: "attached", ...b }),
  { do: "await", what: "shown", key: "b", ms: 3000 },
  { do: "advance", ms: 3000 },
  // What is no event is passed over, and what comes with one is not minded.
  { do: "say", text: "[]" },
  say({ type: "attached", threadId: "thread-1", tabId: "" }),
  say({ type: "attached", threadId: "thread-1" }),
  say({ type: "attached", threadId: "  thread-3 ", tabId: "\ttab-c\n", more: 1 }),
  say({ type: "unknown", ...a }),
  say({ type: "shown", ...a, shown: "no" }),
  say({ type: "loadFailed", ...a, url: "http://a/", code: 1.5, description: "half" }),
  say({ type: "loadFailed", ...a, url: "http://localhost:1/", code: -102, description: "ERR_CONNECTION_REFUSED" }),
  say({ type: "loadFailed", ...b, url: `http://b/${"x".repeat(2050)}`, code: -2, description: "" }),
  // Of a tab it never attached.
  say({ type: "loadFailed", threadId: "thread-2", tabId: "tab-z", url: "http://z/", code: -7, description: "late" }),
  { do: "turn", threadId: "thread-1", active: true },
  { do: "pointer", key: "a", phase: "move", x: 1.5, y: 20 },
  { do: "pointer", key: "a", phase: "click", x: 0, y: -3 },
  { do: "viewerSize", key: "a", size: { width: 640, height: 400 } },
  { do: "viewerSize", key: "a", size: null },
  { do: "turn", threadId: "thread-1", active: false },
  // Nobody listens yet.
  say({ type: "cdp", ...a, message: JSON.stringify({ method: "Early", params: {} }) }),
  { do: "connect", key: "a" },
  { do: "ask", key: "a", method: "Page.enable" },
  say({ type: "cdp", ...a, message: JSON.stringify({ method: "Page.heard", params: { n: 1 } }) }),
  say({ type: "cdp", ...b, message: JSON.stringify({ method: "Page.other", params: {} }) }),
  { do: "disconnect", key: "a" },
  say({ type: "cdp", ...a, message: JSON.stringify({ method: "Page.late", params: {} }) }),
  { do: "connect", key: "a" },
  // The page is lost, and what was connected to it ends.
  say({ type: "detached", ...a }),
  { do: "disconnect", key: "a" },
  say({ type: "detached", ...a }),
  { do: "connect", key: "a" },
  say({ type: "attached", ...a }),
  say({ type: "attached", ...a }),
  say({ type: "shown", ...a, shown: false }),
  // What is no JSON ends the channel: nothing is heard from here on.
  { do: "say", text: "{ not json" },
  say({ type: "detached", ...a }),
];

const settle = () => new Promise((resolve) => setTimeout(resolve, 40));

const program = Effect.gen(function* () {
  const input = yield* Queue.unbounded<Uint8Array>();
  const sent: Array<unknown> = [];
  const channel: any = yield* Channel.makeFromInput(Stream.fromQueue(input), (line: string) =>
    Effect.sync(() => sent.push(JSON.parse(line))),
  );
  const changes: Array<unknown> = [];
  for (const attached of [true, false]) {
    yield* channel[attached ? "attached" : "detached"].pipe(
      Stream.runForEach((key: any) => Effect.sync(() => changes.push({ ...key, attached }))),
      Effect.forkScoped,
    );
  }
  yield* Effect.promise(settle);
  const waits: Array<unknown> = [];
  const heard: Array<unknown> = [];
  const pages = new Map<string, { scope: any; socket: WebSocket; asked: number }>();
  const done: Array<unknown> = [];
  for (const [index, step] of steps.entries()) {
    const key = keys[step.key];
    let connected: boolean | undefined;
    switch (step.do) {
      case "say":
        yield* Queue.offer(input, new TextEncoder().encode(`${step.text}\n`));
        break;
      case "await":
        yield* channel[step.what === "shown" ? "awaitShown" : "awaitAttached"](key, step.ms).pipe(
          Effect.tap((result: boolean) => Effect.sync(() => waits.push({ step: index, result }))),
          Effect.forkScoped,
        );
        break;
      case "advance":
        yield* TestClock.adjust(step.ms);
        break;
      case "turn":
        yield* channel.turn(step.threadId, step.active);
        break;
      case "pointer":
        yield* channel.pointer(key, { phase: step.phase, x: step.x, y: step.y });
        break;
      case "viewerSize":
        yield* channel.viewerSize(key, step.size);
        break;
      case "connect": {
        const scope = yield* Scope.make();
        const endpoint: any = yield* Effect.exit(channel.endpoint(key).pipe(Scope.provide(scope)));
        connected = Exit.isSuccess(endpoint);
        if (!Exit.isSuccess(endpoint)) break;
        const socket = new WebSocket(endpoint.value as string);
        socket.onmessage = (event) => heard.push(JSON.parse(event.data));
        socket.onclose = () => heard.push("closed");
        yield* Effect.promise(() => new Promise((resolve) => (socket.onopen = resolve)));
        pages.set(step.key, { scope, socket, asked: 0 });
        break;
      }
      case "ask": {
        const page = pages.get(step.key)!;
        page.asked += 1;
        page.socket.send(JSON.stringify({ id: page.asked, method: step.method, params: {} }));
        break;
      }
      case "disconnect":
        yield* Scope.close(pages.get(step.key)!.scope, Exit.void);
        pages.delete(step.key);
        break;
    }
    yield* Effect.promise(settle);
    const about: Record<string, unknown> = {};
    for (const [name, one] of Object.entries(keys)) {
      about[name] = {
        attached: yield* channel.isAttached(one),
        shown: channel.isShown(one),
        loadFailure: channel.loadFailure(one) ?? null,
      };
    }
    done.push({
      step,
      ...(connected === undefined ? {} : { connected }),
      about,
      sent: sent.splice(0),
      changes: changes.splice(0),
      waits: waits.splice(0),
      heard: heard.splice(0),
    });
  }
  return done;
});

const recorded = await Effect.runPromise(
  program.pipe(Effect.scoped, Effect.provide(TestClock.layer())) as any,
);
writeFileSync(path.join(process.argv[2]!, "desktop_channel.json"), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);

// What upstream's preview `Manager` publishes and answers for a fixed sequence of calls.
// `tests/it/sessions.rs` runs the same sequence.
import { writeFileSync } from "node:fs";
import * as path from "node:path";

import { load } from "./resolve.ts";

const Effect = await import("effect/Effect");
const Exit = await import("effect/Exit");
const Cause = await import("effect/Cause");
const Layer = await import("effect/Layer");
const Schema = await import("effect/Schema");
const PubSub = await import("effect/PubSub");
const TestClock = await import("effect/testing/TestClock");
const NodeCrypto = await import("@effect/platform-node/NodeCrypto");
const contracts = await load("packages/contracts/src/index.ts");
const Manager = await load("apps/server/src/preview/Manager.ts");

const encodeEvent = Schema.encodeSync(Schema.toCodecJson(contracts.PreviewEvent));
const encodeSnapshot = Schema.encodeSync(Schema.toCodecJson(contracts.PreviewSessionSnapshot));
const encodeList = Schema.encodeSync(Schema.toCodecJson(contracts.PreviewListResult));
const encodeError = Schema.encodeSync(Schema.toCodecJson(contracts.PreviewError));

const program = Effect.gen(function* () {
  const manager = yield* Manager.PreviewManager;
  const events = yield* manager.subscribeEvents;
  const steps: Array<unknown> = [];
  const step = (name: string, run: any, encode: (value: any) => unknown = () => null) =>
    Effect.gen(function* () {
      const exit = yield* Effect.exit(run);
      const outcome = Exit.isSuccess(exit)
        ? { ok: encode(exit.value) }
        : { error: encodeError(Cause.squash(exit.cause) as any) };
      const published = yield* PubSub.takeUpTo(events, 100);
      steps.push({ name, ...outcome, events: published.map((event: any) => encodeEvent(event)) });
    });

  const opened: Array<any> = [];
  const open = (name: string, input: any) =>
    step(
      name,
      manager.open(input).pipe(Effect.tap((snapshot: any) => Effect.sync(() => opened.push(snapshot)))),
      encodeSnapshot,
    );
  const tab = (index: number) => ({
    threadId: opened[index].threadId,
    tabId: opened[index].tabId,
  });

  yield* open("open-server", {
    threadId: "thread-1",
    url: "localhost:5173",
    runtime: "server",
    viewport: { _tag: "freeform", width: 390, height: 844 },
    colorScheme: "dark",
    zoomFactor: 1.25,
  });
  yield* open("open-blank", { threadId: "thread-1" });
  yield* open("open-owned", {
    threadId: "thread-2",
    url: "https://example.com",
    runtime: "server",
    reveal: true,
    automationOwner: "session-1",
    profileId: "work",
    openerTabId: "tab_9",
  });
  yield* step("open-refused", manager.open({ threadId: "thread-1", url: "file:///etc/passwd" }));
  const loaded = {
    navStatus: { _tag: "Success", url: "http://localhost:5173/", title: "App" },
    canGoBack: false,
    canGoForward: true,
  };
  yield* step("report-server-tab-by-client", manager.reportStatus({ ...tab(0), ...loaded }));
  yield* step("report-server-tab", manager.reportStatus({ ...tab(0), ...loaded, serverControlled: true }));
  yield* step(
    "report-failed",
    manager.reportStatus({
      ...tab(1),
      navStatus: {
        _tag: "LoadFailed",
        url: "http://localhost:1/",
        title: "",
        code: -102,
        description: "ERR_CONNECTION_REFUSED",
      },
      canGoBack: true,
      canGoForward: false,
    }),
  );
  yield* step("report-unknown", manager.reportStatus({ threadId: "thread-1", tabId: "tab_404", ...loaded }));
  yield* step(
    "resize",
    manager.resize({ ...tab(0), viewport: { _tag: "preset", width: 375, height: 667, presetId: "iphone-se" } }),
    encodeSnapshot,
  );
  yield* step(
    "adjust",
    manager.adjust({ ...tab(0), colorScheme: "light", zoomFactor: 1, hardReload: true, clear: "cache" }),
    encodeSnapshot,
  );
  yield* step("adjust-zoom", manager.adjust({ ...tab(0), zoomFactor: 0.5 }), encodeSnapshot);
  yield* step("headless", manager.markHeadless(tab(0)));
  yield* step("headless-again", manager.markHeadless(tab(0)));
  yield* step("reveal", manager.requestReveal({ ...tab(2), force: false }));
  yield* step("list", manager.list({ threadId: "thread-1" }), encodeList);
  yield* step("close-one", manager.close(tab(1)));
  yield* step("close-unknown", manager.close({ threadId: "thread-1", tabId: "tab_404" }));
  yield* step("close-thread", manager.close({ threadId: "thread-1" }));
  yield* step("list-after", manager.list({ threadId: "thread-1" }), encodeList);
  yield* step("list-other", manager.list({ threadId: "thread-2" }), encodeList);
  return steps;
});

const steps = await Effect.runPromise(
  program.pipe(
    Effect.scoped,
    Effect.provide(Manager.layer.pipe(Layer.provide(NodeCrypto.layer))),
    Effect.provide(TestClock.layer()),
  ) as any,
);

// The process's own random ids.
const epoch = JSON.stringify(steps).match(/"serverEpoch":"([0-9a-f-]{36})"/)![1]!;
const text = JSON.stringify(steps, null, 1)
  .replaceAll(epoch, "<epoch>")
  .replace(/("revealRequest": \{\s*"id": )"[0-9a-f-]{36}"/g, '$1"<id>"');
writeFileSync(path.join(process.argv[2]!, "sessions.json"), `${text}\n`);

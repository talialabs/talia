// Which tabs upstream's `ServerBrowser` gives to the desktop app, and what it
// says of those the app did not take. The channel, the sessions and the broker
// are upstream's own; the pages are stand-ins. `tests/it/desktop_choice.rs`
// does the same.
import { EventEmitter } from "node:events";
import { mkdtempSync, writeFileSync } from "node:fs";
import * as path from "node:path";

import { load } from "./resolve.ts";

const Effect = await import("effect/Effect");
const Exit = await import("effect/Exit");
const Layer = await import("effect/Layer");
const PubSub = await import("effect/PubSub");
const Queue = await import("effect/Queue");
const Stream = await import("effect/Stream");
const TestClock = await import("effect/testing/TestClock");
const FetchHttpClient = await import("effect/http/FetchHttpClient");
const NodeCrypto = await import("@effect/platform-node/NodeCrypto");
const NodeServices = await import("@effect/platform-node/NodeServices");
const Broker = await load("apps/server/src/mcp/PreviewAutomationBroker.ts");
const Channel = await load("apps/server/src/preview/DesktopBrowserChannel.ts");
const Manager = await load("apps/server/src/preview/Manager.ts");
const Activity = await load("apps/server/src/preview/PreviewAgentActivity.ts");
const PreviewBrowser = await load("apps/server/src/preview/PreviewBrowser.ts");
const ServerBrowser = await load("apps/server/src/preview/ServerBrowser.ts");
const ServerConfig = await load("apps/server/src/config.ts");
const ServerEnvironment = await load("apps/server/src/environment/ServerEnvironment.ts");

const pages: Array<string> = [];
const makeSession = () => {
  const events = new EventEmitter();
  return {
    on: (name: string, callback: any) => events.on(name, callback),
    off: (name: string, callback: any) => events.off(name, callback),
    detach: async () => {},
    send: async (method: string, input: any) => {
      if (method === "Page.getNavigationHistory") return { currentIndex: 0, entries: [{}] };
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
      if (method === "Page.createIsolatedWorld")
        return { executionContextId: input.worldName === "t3-preview-viewport" ? 9 : 7 };
      if (method === "Runtime.evaluate" && input.contextId === 9)
        return { result: { value: { width: 1000, height: 600 } } };
      return { result: { value: "" } };
    },
  };
};
const makePage = () => {
  const events = new EventEmitter();
  let url = "about:blank";
  let closed = false;
  const page: any = {
    on: (name: string, callback: any) => events.on(name, callback),
    once: (name: string, callback: any) => events.once(name, callback),
    off: (name: string, callback: any) => events.off(name, callback),
    setDefaultTimeout() {},
    setDefaultNavigationTimeout() {},
    context: () => context,
    mainFrame: () => page,
    frames: () => [page],
    url: () => url,
    title: async () => "",
    viewportSize: () => ({ width: 1280, height: 800 }),
    setViewportSize: async () => {},
    goto: async (next: string) => {
      url = next;
      events.emit("load");
    },
    reload: async () => {},
    emulateMedia: async () => {},
    waitForLoadState: async () => {},
    evaluate: async () => undefined,
    isClosed: () => closed,
    close: async () => {
      if (closed) return;
      closed = true;
      events.emit("close");
    },
  };
  const context: any = {
    newPage: async () => page,
    pages: () => [page],
    newCDPSession: async () => makeSession(),
    close: async () => page.close(),
  };
  return page;
};
const contexts = Layer.succeed(ServerBrowser.ServerBrowserContextsProvider, {
  grantPreviewPermissions: async () => {},
  presentAsChrome: async () => {},
  create: () => ({
    contextFor: async () => {
      pages.push("own browser");
      return makePage().context();
    },
    scratchPage: async () => makePage(),
    connectDesktopPage: async () => {
      pages.push("app");
      return { browser: { close: async () => {} }, page: makePage() };
    },
    clearProfile: async () => {},
    close: async () => {},
  }),
} as any);

const settle = () => new Promise((resolve) => setTimeout(resolve, 60));
const thread = "thread-1";
const scope = {
  environmentId: "environment-1",
  thread: { threadId: thread, providerSessionId: "agent", providerInstanceId: "codex" },
  client: undefined,
  requestNamespace: "agent",
  capabilities: new Set(["preview"]),
  issuedAt: 1,
};
const attached = (tab: number) => ({ do: "say", type: "attached", tab });
const detached = (tab: number) => ({ do: "say", type: "detached", tab });
const status = (tab: number) => ({ do: "status", tab });
// An agent's call that needs the tab's page.
const reuse = (tab: number) => ({ do: "reuse", tab });
const open = { do: "open" };
const advance = (ms: number) => ({ do: "advance", ms });

const scenarios: Array<{ name: string; app: boolean; steps: Array<any> }> = [
  { name: "no app", app: false, steps: [open, status(0)] },
  { name: "the app takes it at once", app: true, steps: [open, attached(0), status(0), advance(10_000)] },
  {
    name: "the app takes it late",
    app: true,
    steps: [open, advance(999), advance(1), advance(1500), attached(0), advance(10_000), status(0)],
  },
  {
    name: "the app never takes it, and comes too late",
    app: true,
    steps: [open, advance(9_999), advance(1), status(0), attached(0), status(0)],
  },
  {
    name: "the app loses it and has it again",
    app: true,
    steps: [open, attached(0), detached(0), attached(0), status(0)],
  },
  {
    name: "the app loses it for good",
    app: true,
    steps: [open, attached(0), detached(0), status(0), reuse(0), advance(5_000), advance(5_000)],
  },
  {
    name: "on screen or not",
    app: true,
    steps: [
      open,
      attached(0),
      { do: "say", type: "shown", tab: 0, shown: false },
      status(0),
      { do: "say", type: "shown", tab: 0, shown: true },
      status(0),
    ],
  },
  {
    name: "two tabs, one after the other",
    app: true,
    steps: [open, open, advance(2_000), attached(1), attached(0), advance(2_000), status(0), status(1)],
  },
];

const run = (scenario: (typeof scenarios)[number]) =>
  Effect.gen(function* () {
    const input = yield* Queue.unbounded<Uint8Array>();
    const sent: Array<unknown> = [];
    const channel = scenario.app
      ? Layer.effect(
          Channel.DesktopBrowserChannel,
          Channel.makeFromInput(Stream.fromQueue(input), (line: string) =>
            Effect.sync(() => sent.push(JSON.parse(line))),
          ),
        )
      : Channel.layer;
    const home = mkdtempSync(path.join(process.env.HOME!, "choice-"));
    const layer = ServerBrowser.layer.pipe(
      Layer.provideMerge(
        Layer.mergeAll(
          Broker.layer,
          Manager.layer,
          Layer.succeed(ServerEnvironment.ServerEnvironment, {
            getEnvironmentId: Effect.succeed("environment-1"),
            getDescriptor: Effect.die("unused"),
          } as any),
          PreviewBrowser.layer.pipe(Layer.provide(FetchHttpClient.layer)),
          channel,
          Activity.layer,
          contexts,
        ).pipe(
          Layer.provideMerge(ServerConfig.layerTest(home, { prefix: "choice-" })),
          Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
        ),
      ),
    );
    return yield* Effect.gen(function* () {
      const broker: any = yield* Broker.PreviewAutomationBroker;
      const manager: any = yield* Manager.PreviewManager;
      const events = yield* manager.subscribeEvents;
      const tabs: Array<string> = [];
      const statuses: Array<unknown> = [];
      yield* Effect.promise(settle);
      const done: Array<unknown> = [];
      for (const [index, step] of scenario.steps.entries()) {
        switch (step.do) {
          case "open": {
            const opened = yield* manager.open({ threadId: thread, runtime: "server" });
            tabs.push(opened.tabId);
            break;
          }
          case "advance":
            yield* TestClock.adjust(step.ms);
            break;
          case "say": {
            const { do: _, tab, ...event } = step;
            const said = { ...event, threadId: thread, tabId: tabs[tab] };
            yield* Queue.offer(input, new TextEncoder().encode(`${JSON.stringify(said)}\n`));
            break;
          }
          case "status":
          case "reuse":
            yield* broker.invoke({
              scope,
              operation: step.do === "status" ? "status" : "open",
              tabId: tabs[step.tab],
              input: step.do === "status" ? {} : { show: false },
              timeoutMs: 60_000,
            }).pipe(
              Effect.exit,
              Effect.tap((exit: any) =>
                Effect.sync(() =>
                  statuses.push({
                    step: index,
                    ...(Exit.isSuccess(exit)
                      ? {
                          visible: (exit.value as any).visible,
                          profileWarning: (exit.value as any).profileWarning ?? null,
                        }
                      : { failed: true }),
                  }),
                ),
              ),
              Effect.forkScoped,
            );
            break;
        }
        yield* Effect.promise(settle);
        // What a page says of itself has a comparison of its own.
        const published = (yield* PubSub.takeUpTo(events, 100))
          .filter((event: any) => event.type === "opened" || event.type === "resized")
          .map((event: any) => ({
            type: event.type,
            tab: tabs.indexOf(event.tabId),
            headless: event.snapshot.headless ?? null,
          }));
        done.push({
          step,
          events: published,
          pages: pages.splice(0),
          released: sent.splice(0).flatMap((said: any) => (said.type === "release" ? [tabs.indexOf(said.tabId)] : [])),
          statuses: statuses.splice(0),
        });
      }
      return { ...scenario, steps: done };
    }).pipe(Effect.provide(layer));
  });

const recorded: Array<unknown> = [];
for (const scenario of scenarios) {
  recorded.push(
    await Effect.runPromise(run(scenario).pipe(Effect.scoped, Effect.provide(TestClock.layer())) as any),
  );
}
writeFileSync(path.join(process.argv[2]!, "desktop_choice.json"), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);

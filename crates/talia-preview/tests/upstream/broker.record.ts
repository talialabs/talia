// What upstream's `PreviewAutomationBroker` asks the server's browser and tells
// the agent over one scripted run of calls and answers, and what the tools
// around it refuse. `tests/it/broker.rs` runs the same script.
import { writeFileSync } from "node:fs";
import * as path from "node:path";

import { load } from "./resolve.ts";

const Effect = await import("effect/Effect");
const Exit = await import("effect/Exit");
const Cause = await import("effect/Cause");
const Layer = await import("effect/Layer");
const Schema = await import("effect/Schema");
const Stream = await import("effect/Stream");
const NodeCrypto = await import("@effect/platform-node/NodeCrypto");
const NodeServices = await import("@effect/platform-node/NodeServices");
const contracts = await load("packages/contracts/src/index.ts");
const shared = await load("packages/shared/src/previewViewport.ts");
const Broker = await load("apps/server/src/mcp/PreviewAutomationBroker.ts");

const encodeError = Schema.encodeSync(Schema.toCodecJson(contracts.PreviewAutomationError));
const environmentId = "environment-1";
const scope = (session: string) => ({
  environmentId,
  requestNamespace: session,
  thread: { threadId: "thread-1", providerSessionId: session, providerInstanceId: "codex" },
  client: undefined,
  capabilities: new Set(["preview"]),
  issuedAt: 1,
});

const error = (tag: string, message: string, detail?: unknown) => ({
  ok: false,
  error: { _tag: tag, message, ...(detail === undefined ? {} : { detail }) },
});
const ok = (result: unknown) => ({ ok: true, result });
const tab = (tabId: string | null) => ok({ available: true, tabId });

const long = "x".repeat(499) + "😀 and more";
const steps: Array<any> = [
  { operation: "status", answer: tab(null) },
  { operation: "open", answer: tab("tab_a") },
  { operation: "status", answer: tab("tab_a") },
  { operation: "open", session: "session-2", answer: tab("tab_z") },
  { operation: "navigate", tabId: "tab_b", answer: tab("tab_b") },
  { operation: "evaluate", answer: ok(3) },
  { operation: "resize", session: "session-2", timeoutMs: 5000, answer: ok({ tabId: "tab_z" }) },
  { operation: "navigate", answer: error("PreviewAutomationTabNotFoundError", "gone") },
  { operation: "navigate", answer: error("PreviewAutomationTabNotFoundError", "gone") },
  { operation: "navigate", tabId: "tab_b", answer: error("PreviewAutomationTabNotFoundError", "gone") },
  { operation: "open", answer: tab("tab_c") },
  { operation: "status", updateCurrentTab: false, tabId: "tab_d", timeoutMs: 500, answer: tab("tab_d") },
  { operation: "status", answer: tab("tab_c") },
  { operation: "close", tabId: "tab_other", answer: ok({}) },
  { operation: "status", answer: tab("tab_c") },
  { operation: "close", tabId: "tab_c", answer: ok({}) },
  { operation: "status", answer: tab(null) },
  { operation: "open", answer: tab("tab_e") },
  { operation: "status", answer: tab(null) },
  { operation: "status", answer: tab(null) },
  ...[
    "agentMismatch",
    "unclaimedTab",
    "humanControl",
    "tabRequired",
    "closed",
    "interrupted",
    "dialogPending",
    "tabLimit",
    "no such reason",
    undefined,
  ].map((reason) => ({
    operation: "navigate",
    answer: error("PreviewAutomationControlInterruptedError", "stopped", reason),
  })),
  { operation: "navigate", answer: error("PreviewAutomationExecutionError", "Navigation to http://localhost:1/ failed: ERR_CONNECTION_REFUSED") },
  { operation: "navigate", answer: error("PreviewAutomationExecutionError", long) },
  { operation: "open", answer: error("PreviewAutomationUnknownProfileError", "No browser profile is named \"x\".") },
  { operation: "navigate", answer: error("PreviewAutomationTimeoutError", "page.goto: Timeout 15000ms exceeded.") },
  { operation: "navigate", answer: error("PreviewAutomationTimeoutError", "late", { timeoutMs: 400 }) },
  { operation: "navigate", answer: error("PreviewAutomationTimeoutError", "late", { timeoutMs: 90000, reason: "element is not visible" }) },
  { operation: "snapshot", answer: error("PreviewAutomationTimeoutError", "late", { timeoutMs: 10000, pendingStages: ["screenshot", "accessibility tree"] }) },
  { operation: "click", input: { locator: "role=button" }, answer: error("PreviewAutomationInvalidSelectorError", "bad") },
  { operation: "click", input: { selector: "div >>" }, answer: error("PreviewAutomationInvalidSelectorError", "bad") },
  { operation: "click", input: { x: 1, y: 2 }, answer: error("PreviewAutomationInvalidSelectorError", "bad") },
  { operation: "click", input: { locator: "aria-ref=t3-1-e2" }, answer: error("PreviewAutomationInvalidSelectorError", "stale", { staleRef: true }) },
  { operation: "type", input: { locator: "role=button" }, answer: error("PreviewAutomationTargetNotEditableError", "not an <input>") },
  { operation: "type", input: {}, answer: error("PreviewAutomationTargetNotEditableError", "not editable", { selectorKind: "focused-element" }) },
  { operation: "type", input: {}, answer: error("PreviewAutomationTargetNotEditableError", "not editable") },
  { operation: "evaluate", answer: error("PreviewAutomationResultTooLargeError", "big", { maximumBytes: 64000 }) },
  { operation: "evaluate", answer: error("PreviewAutomationResultTooLargeError", "big") },
  { operation: "waitFor", timeoutMs: 700, answer: error("PreviewAutomationUnavailableError", "no") },
];

const resultsOf = (steps: ReadonlyArray<any>) =>
  Effect.scoped(
    Effect.gen(function* () {
      const broker = yield* Broker.make;
      const events = yield* broker.connect(
        {
          clientId: contracts.SERVER_BROWSER_AUTOMATION_CLIENT_ID,
          environmentId,
          supportedOperations: [...contracts.PREVIEW_AUTOMATION_SERVER_OPERATIONS],
        },
        { preferred: true },
      );
      let answer: any;
      let asked: any;
      yield* Stream.runForEach(events, (event: any) => {
        if (event.type !== "request") return Effect.void;
        const { requestId, threadId, tabId, tabIdExplicit, agentSessionId, operation, input, timeoutMs } =
          event.request;
        asked = {
          requestId,
          threadId,
          tabId: tabId ?? null,
          tabIdExplicit,
          agentSessionId,
          operation,
          input,
          timeoutMs,
        };
        return broker.respond({
          clientId: contracts.SERVER_BROWSER_AUTOMATION_CLIENT_ID,
          connectionId: event.connectionId,
          requestId,
          ...answer,
        });
      }).pipe(Effect.forkScoped);
      yield* Effect.yieldNow;

      const recorded = [];
      for (const step of steps) {
        const session = step.session ?? "session-1";
        answer = step.answer;
        const exit = yield* Effect.exit(
          broker.invoke({
            scope: scope(session),
            operation: step.operation,
            input: step.input ?? {},
            ...(step.tabId === undefined ? {} : { tabId: step.tabId }),
            ...(step.timeoutMs === undefined ? {} : { timeoutMs: step.timeoutMs }),
            ...(step.updateCurrentTab === undefined
              ? {}
              : { updateCurrentTab: step.updateCurrentTab }),
          }),
        );
        let outcome;
        if (Exit.isSuccess(exit)) outcome = { ok: exit.value };
        else {
          const failure: any = Cause.squash(exit.cause);
          // `message` is what the `preview_*` tools tell, `json` what the
          // `t3_preview_*` ones do.
          outcome = {
            error: { tag: failure._tag, message: failure.message, json: encodeError(failure) },
          };
        }
        recorded.push({ step, asked, outcome });
      }
      return recorded;
    }),
  );

// The connection's id is random.
const calls = await Effect.runPromise(
  resultsOf(steps).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))),
);

/** What the decoder says of arguments that fit the advertised schema. */
const refusal = (name: string, input: unknown, errors: "all" | "first" = "all") => {
  const decode = Schema.decodeUnknownExit((contracts as any)[name], { errors });
  const exit = decode(input);
  if (Exit.isSuccess(exit)) return { name, input, message: null };
  const failure: any = Cause.squash(exit.cause);
  return { name, input, message: failure.message };
};
const open = "PreviewAutomationOpenInput";
const navigate = "PreviewAutomationNavigateInput";
const resize = "PreviewAutomationResizeInput";
const target = { kind: "environment-port", port: 3000 };
const refusals = [
  refusal(open, { tabId: "tab_1", reuseExistingTab: false }),
  refusal(open, { tabId: "tab_1", reuseExistingTab: true }),
  refusal(navigate, {}),
  refusal(navigate, { url: "http://localhost:1", target }),
  refusal(navigate, { target }),
  refusal(resize, { mode: "fill", width: 300 }),
  refusal(resize, { mode: "fill", height: 300 }),
  refusal(resize, { mode: "fill", preset: "iphone-se" }),
  refusal(resize, { mode: "fill", orientation: "portrait" }),
  refusal(resize, { mode: "fill", width: 300, height: 300 }),
  refusal(resize, { mode: "freeform" }),
  refusal(resize, { mode: "freeform", width: 300, height: 300, preset: "iphone-se" }),
  refusal(resize, { mode: "freeform", width: 300, height: 300, orientation: "landscape" }),
  refusal(resize, { mode: "freeform", width: 3840, height: 2161 }),
  refusal(resize, { mode: "freeform", width: 3840, height: 2160 }),
  refusal(resize, { mode: "preset" }),
  refusal(resize, { mode: "preset", preset: "iphone-se", width: 300, height: 300 }),
  refusal(resize, { mode: "preset", preset: "iphone-se", orientation: "landscape" }),
  ...Object.entries({
    PreviewAutomationClickInput: [
      {},
      { locator: "a" },
      { selector: "a", locator: "b" },
      { x: 1 },
      { x: 1, y: 2 },
      { x: 1, y: 2, locator: "a" },
    ],
    PreviewAutomationHoverInput: [{}, { y: 2 }, { selector: "a" }],
    PreviewAutomationSelectInput: [
      { values: [] },
      { values: [], selector: "a", locator: "b" },
      { values: ["x"], locator: "a" },
    ],
    PreviewAutomationDragInput: [{ source: "a", target: "b" }],
    PreviewAutomationUploadInput: [
      { paths: [] },
      { paths: ["/a"], selector: "a", locator: "b" },
    ],
    PreviewAutomationTypeInput: [{ text: "" }, { text: "a", selector: "a", locator: "b" }],
    PreviewAutomationPressInput: [{ key: " " }, { key: "a" }],
    PreviewAutomationScrollInput: [
      {},
      { deltaX: 0 },
      { deltaY: 1, selector: "a", locator: "b" },
    ],
    PreviewAutomationWaitForInput: [
      {},
      { timeoutMs: 5 },
      { selector: "a", locator: "b" },
      { text: " x " },
      { urlIncludes: "/a" },
    ],
  }).flatMap(([name, inputs]) => inputs.map((input) => refusal(name, input, "first"))),
  // What the decoder says of a member an action needs, and of blank ones.
  ...(
    [
      ["Type", {}],
      ["Press", {}],
      ["Press", { key: "" }],
      ["Press", { key: " a" }],
      ["Select", { locator: "a" }],
      ["Select", { values: Array(101).fill("a"), locator: "a" }],
      ["Drag", {}],
      ["Drag", { source: "a" }],
      ["Upload", {}],
      ["Upload", { paths: [""] }],
      ["Upload", { paths: Array(20).fill("/a") }],
      ["Upload", { paths: Array(21).fill("/a") }],
      ["Upload", { paths: [...Array(20).fill("/a"), ""] }],
      ["Upload", { paths: Array(21).fill("/a"), selector: "a", locator: "b" }],
      ["Click", { locator: " " }],
      ["Drag", { source: " ", target: "b" }],
      ["WaitFor", { text: " " }],
      ["WaitFor", { urlIncludes: " " }],
    ] as const
  ).map(([name, input]) => refusal(`PreviewAutomation${name}Input`, input, "first")),
];

const viewports = [
  ...shared.PREVIEW_VIEWPORT_PRESETS.flatMap((preset: any) =>
    [undefined, "portrait", "landscape"].map((orientation) => ({
      mode: "preset",
      preset: preset.id,
      ...(orientation === undefined ? {} : { orientation }),
    })),
  ),
  { mode: "fill" },
  { mode: "freeform", width: 640, height: 480 },
].map((input) => ({ input, setting: shared.resolvePreviewViewport(input) }));

const refused = new contracts.PreviewAutomationUnavailableError({
  capability: "preview",
  environmentId,
  threadId: "thread-1",
  providerSessionId: "session-1",
  providerInstanceId: "codex",
});
const unavailable = { message: refused.message, json: encodeError(refused) };

writeFileSync(
  path.join(process.argv[2]!, "broker.json"),
  `${JSON.stringify({ calls, refusals, viewports, unavailable }, null, 1).replace(
    /"connectionId": "[^"]+"/g,
    '"connectionId": "connection"',
  )}\n`,
);

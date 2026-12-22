// talia: records what upstream's device tools answer. The part of upstream's
// McpDeviceToolkit.test.ts that sets its world up comes before this (see
// record-tools.sh). Writes the cases that tests/it/agents.rs replays on talia.
import * as NodeFS from "node:fs";
import {
  DeviceOperationError as TaliaOperationError,
  OrchestrationV2ThreadShell,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { agentDeviceSession as taliaSession } from "../device/AgentDeviceTarget.ts";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";

const iphone = {
  hostId: "local",
  id: "A1",
  platform: "ios" as const,
  name: "iPhone 17",
  version: "iOS 26.0",
  booted: true,
  physical: false,
};
const ipad = { ...iphone, id: "B2", name: "iPad", booted: false };
const pixel = {
  hostId: "local",
  id: "emulator-5554",
  platform: "android" as const,
  name: "Pixel 9",
  version: "Android 16",
  booted: true,
  physical: false,
};
const world = {
  hosts: [
    {
      id: "local",
      label: "This machine",
      platforms: [
        { platform: "ios" as const, available: true },
        { platform: "android" as const, available: true },
      ],
      hubInstalled: true,
      agentDeviceInstalled: true,
      kind: "local" as const,
    },
  ],
  hostStatus: "ready" as const,
  hostStatuses: { local: { status: "ready" as const } },
  devices: [iphone, ipad, pixel],
  sessions: [],
  onboardingCompleted: true,
  agentAccessEnabled: true,
  hubBasePath: "/api/device-hub",
  revision: 1,
};
// A 1×1 PNG.
const pixelPng = new Uint8Array(
  Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
    "base64",
  ),
);
const sessionOf = (holder: ThreadId, device: typeof iphone | typeof pixel) => ({
  threadId: holder,
  hostId: "local",
  deviceId: DeviceId.make(device.id),
  platform: device.platform,
  openedAt: "2026-09-08T00:00:00.000Z",
});

interface Case {
  readonly name: string;
  readonly tool: string;
  readonly arguments: Record<string, unknown>;
  readonly access?: boolean;
  /** What thread and device have open beforehand, as `[thread, device id]`. */
  readonly open?: ReadonlyArray<readonly [string, string]>;
  readonly disabled?: boolean;
  readonly shot?: "png" | "short";
}

const running = ThreadId.make("thread-running");
const cases: ReadonlyArray<Case> = [
  { name: "list_without_access", tool: "device_list", arguments: {}, access: false },
  { name: "list_disabled", tool: "device_list", arguments: {}, disabled: true },
  { name: "list_unknown_host", tool: "device_list", arguments: { hostId: "nowhere" } },
  { name: "list", tool: "device_list", arguments: {} },
  { name: "list_by_label", tool: "device_list", arguments: { hostId: "THIS MACHINE" } },
  { name: "list_open", tool: "device_list", arguments: {}, open: [["thread-device-test", "A1"]] },
  { name: "open_either_platform", tool: "device_open", arguments: {} },
  { name: "open_unknown", tool: "device_open", arguments: { deviceId: "nope" } },
  { name: "open_ios", tool: "device_open", arguments: { deviceId: "A1" } },
  { name: "open_android_held", tool: "device_open", arguments: { platform: "android" }, open: [["thread-running", "emulator-5554"]] },
  { name: "screenshot_nothing_open", tool: "device_screenshot", arguments: {} },
  { name: "screenshot_not_open", tool: "device_screenshot", arguments: { deviceId: "B2" }, open: [["thread-device-test", "A1"]] },
  { name: "screenshot", tool: "device_screenshot", arguments: {}, open: [["thread-device-test", "A1"]], shot: "png" },
  { name: "screenshot_rejected", tool: "device_screenshot", arguments: {}, open: [["thread-device-test", "A1"]], shot: "short" },
  { name: "screenshot_without_access", tool: "device_screenshot", arguments: {}, access: false },
  { name: "close", tool: "device_close", arguments: { deviceId: "A1" }, open: [["thread-device-test", "A1"]] },
  { name: "close_without_access", tool: "device_close", arguments: {}, access: false },
];

const find = (id: string) => world.devices.find((found) => found.id === id)!;

const overridesOf = (
  one: Case,
): Partial<DeviceService.DeviceService["Service"]> => {
  const sessions = (one.open ?? []).map(([holder, id]) => sessionOf(ThreadId.make(holder), find(id)));
  const now = {
    ...world,
    sessions,
    ...(one.disabled ? { hostStatus: "disabled" as const } : {}),
  };
  return {
    state: Effect.succeed(now),
    list: Effect.succeed(now),
    agentReadinessIfSupported: () => Effect.succeed(readiness),
    open: (input) => Effect.succeed({ ...sessionOf(input.threadId, find(input.deviceId)) }),
    sessionsForThread: (id) => Effect.succeed(sessions.filter((open) => open.threadId === id)),
    locateDevice: (input) =>
      Effect.succeed(Option.fromNullishOr(world.devices.find((found) => found.id === input.deviceId))),
    locateSession: (input) =>
      Effect.succeed(
        Option.fromNullishOr(
          sessions.find((open) => open.threadId === input.threadId && open.deviceId === input.deviceId),
        ),
      ),
    agentClaims: (opened) =>
      Effect.succeed(
        sessions.filter(
          (open) => open.threadId !== opened.threadId && open.deviceId === opened.deviceId,
        ),
      ),
    releaseIdleClaim: (_claim, idle) => idle,
    screenshot: ({ deviceId }) =>
      one.shot === "short"
        ? Effect.fail(
            new TaliaOperationError({
              operation: "screenshot",
              reason: "hub_rejected",
              cause: "The hub returned 3 bytes without a complete PNG.",
            }),
          )
        : Effect.succeed({ device: find(deviceId), png: pixelPng }),
    close: () => Effect.void,
    agentTarget: (input) =>
      taliaSession(input.threadId, input.hostId, input.deviceId).pipe(
        Effect.provide(NodeCrypto.layer),
        Effect.orDie,
        Effect.map((session) => ({
          agentDeviceId: input.deviceId,
          session,
          args: ["--config", "/state/device/hosts/local.json", "--session", session],
        })),
      ),
    agentLauncher: () => Effect.succeedSome("/state/device/targets/one session/agent-device"),
  };
};

it.effect("talia records the device tools", () =>
  Effect.gen(function* () {
    const recorded: Array<unknown> = [];
    let shell: unknown = null;
    for (const one of cases) {
      const result = yield* Effect.scoped(
        Effect.gen(function* () {
          const server = yield* McpServer.McpServer;
          const threads = yield* ThreadManagementService.ThreadManagementService;
          shell = Schema.encodeSync(Schema.toCodecJson(OrchestrationV2ThreadShell))(
            (yield* threads.getThreadShell(threadId))!,
          );
          const answer = yield* server
            .callTool({ name: one.tool, arguments: one.arguments as never })
            .pipe(
              Effect.provideService(
                McpInvocationContext.McpInvocationContext,
                invocation(one.access === false ? [] : ["device"]),
              ),
              Effect.provideService(McpSchema.McpServerClient, client),
            );
          return Schema.encodeSync(Schema.toCodecJson(McpSchema.CallToolResult))(answer);
        }).pipe(
          Effect.provide(
            makeToolkitLayer(
              overridesOf(one),
              Effect.gen(function* () {
                const projections = yield* ProjectionStore.ProjectionStoreV2;
                yield* seedThread(projections, running, "Fix login", "running");
              }),
            ),
          ),
        ),
      );
      recorded.push({ ...one, result });
    }
    NodeFS.writeFileSync(
      process.env.TALIA_OUT!,
      `${JSON.stringify({ shell, cases: recorded }, null, 2)}\n`,
    );
  }),
);

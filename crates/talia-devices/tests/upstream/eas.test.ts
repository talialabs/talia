// Records what upstream's Expo host asks of Expo, what it makes of the answers,
// which project id it finds in an app's configs and what its errors look like on
// the wire, for tests/it/eas.rs and src/eas. record-eas.sh copies this file
// into a private upstream checkout and runs it there. Nothing is sent: the HTTP
// client is the fake below.
import { it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  DeviceBootError,
  DeviceHostUnavailableError,
  DeviceOperationError,
  type EasDeviceHostConfig,
} from "@t3tools/contracts";
import * as SecretResolver from "@t3tools/secret-provider-core/server/SecretResolver";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Redacted from "effect/Redacted";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpClientError from "effect/http/HttpClientError";
import * as HttpClientResponse from "effect/http/HttpClientResponse";
import * as NodeFS from "node:fs";

import * as ServerConfig from "../config.ts";
import * as ProcessRunner from "../processRunner.ts";
import { makeExpoApi, resolveExpoCredential } from "./ExpoApi.ts";
import * as EasDeviceHost from "./EasDeviceHost.ts";
import { findEasProjectId } from "./easProjectId.ts";

const APP_ID = "d763fcb8-d37c-41ea-a773-b54a0ab4a454";
const out: Record<string, unknown> = {};

interface Answer {
  readonly status?: number;
  readonly body?: unknown;
  /** No answer at all. */
  readonly unreachable?: boolean;
  /** A body that is not JSON. */
  readonly raw?: string;
}

const respond = (request: Parameters<Parameters<typeof HttpClient.make>[0]>[0], answer: Answer) =>
  answer.unreachable
    ? Effect.fail(
        new HttpClientError.HttpClientError({
          reason: new HttpClientError.TransportError({ request }),
        }),
      )
    : Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(answer.raw ?? JSON.stringify(answer.body ?? null), {
            status: answer.status ?? 200,
            headers: { "content-type": "application/json" },
          }),
        ),
      );

const bodyOf = (request: any) =>
  request.body._tag === "Uint8Array"
    ? JSON.parse(new TextDecoder().decode(request.body.body))
    : null;

const credential = Effect.gen(function* () {
  return yield* resolveExpoCredential("expo-token");
});

const session = (status: string, remote: unknown) => ({
  data: { deviceRunSessions: { byId: { id: "session-1", status, remoteConfig: remote } } },
});
const remoteConfig = (preview: boolean) => ({
  __typename: "AgentDeviceRunSessionRemoteConfig",
  agentDeviceRemoteSessionUrl: "https://agent.test",
  agentDeviceRemoteSessionToken: "agent-token",
  webPreviewToken: preview ? "preview-token" : null,
  previewApiUrl: preview ? "https://preview.test?token=preview-token" : null,
});

const errorOf = (message: string, extensions?: Record<string, unknown>) => ({
  message,
  ...(extensions ? { extensions } : {}),
});

/** Ways Expo can answer a create, and what upstream says of each. */
const ANSWERS: ReadonlyArray<{ name: string; answer: Answer }> = [
  {
    name: "created",
    answer: { body: { data: { deviceRunSession: { createDeviceRunSession: { id: "s" } } } } },
  },
  {
    name: "user error, null data",
    answer: {
      body: { errors: [errorOf("Not enabled.", { errorType: "USER" })], data: null },
    },
  },
  {
    name: "two user errors",
    answer: {
      body: {
        errors: [errorOf("One.", { errorType: "USER" }), errorOf("Two.", { errorType: "USER" })],
        data: null,
      },
    },
  },
  {
    name: "user error with a code Expo also uses for faults",
    answer: {
      body: {
        errors: [errorOf("Quota.", { errorType: "USER", code: "INTERNAL_SERVER_ERROR" })],
        data: null,
      },
    },
  },
  {
    name: "transient",
    answer: {
      body: { errors: [errorOf("Busy.", { errorType: "USER", isTransient: true })], data: null },
    },
  },
  {
    name: "fault of Expo's",
    answer: { body: { errors: [errorOf("Oops.", { errorType: "SERVER" })], data: null } },
  },
  {
    name: "error code",
    answer: {
      body: {
        errors: [errorOf("Oops.", { errorCode: "INTERNAL_SERVER_ERROR" })],
        data: null,
      },
    },
  },
  {
    name: "errors without extensions, null data",
    answer: { body: { errors: [errorOf("No.")], data: null } },
  },
  {
    name: "errors without data",
    answer: { body: { errors: [errorOf("No.")] } },
  },
  {
    name: "errors beside data",
    answer: {
      body: {
        errors: [errorOf("Half.", { errorType: "USER" })],
        data: { deviceRunSession: null },
      },
    },
  },
  {
    name: "errors at 500",
    answer: { status: 500, body: { errors: [errorOf("Down.", { errorType: "USER" })] } },
  },
  {
    name: "errors at 400",
    answer: { status: 400, body: { errors: [errorOf("Bad.", { errorType: "USER" })] } },
  },
  { name: "bare 400", answer: { status: 400, raw: "no" } },
  { name: "bare 401", answer: { status: 401, raw: "no" } },
  { name: "bare 403", answer: { status: 403, raw: "no" } },
  {
    name: "401 with errors",
    answer: { status: 401, body: { errors: [errorOf("Who.", { errorType: "USER" })] } },
  },
  { name: "bare 404", answer: { status: 404, raw: "no" } },
  { name: "429", answer: { status: 429, raw: "slow down" } },
  { name: "bare 500", answer: { status: 500, raw: "boom" } },
  { name: "bare 502", answer: { status: 502, raw: "bad gateway" } },
  { name: "unreachable", answer: { unreachable: true } },
  { name: "200 not json", answer: { raw: "<html>" } },
  { name: "200 empty object", answer: { body: {} } },
  { name: "200 data of another shape", answer: { body: { data: { deviceRunSession: {} } } } },
  { name: "200 null data", answer: { body: { data: null } } },
  {
    name: "message quoting the credential",
    answer: {
      body: {
        errors: [
          errorOf(`bad header Bearer expo-token and expo-token ${"x".repeat(400)}`, {
            errorType: "USER",
          }),
        ],
        data: null,
      },
    },
  },
];

const fakeExpo = (answer: (operation: string, body: any) => Answer, sent: Array<any>) =>
  HttpClient.make((request) =>
    Effect.suspend(() => {
      const body = bodyOf(request);
      const operation = /(?:query|mutation) (\w+)/.exec(body?.query ?? "")?.[1] ?? "unknown";
      sent.push({
        method: request.method,
        url: request.url,
        headers: { ...request.headers },
        operation,
        body,
      });
      return respond(request, answer(operation, body));
    }),
  );

const services = Layer.mergeAll(
  ProcessRunner.layer,
  ServerConfig.layerTest(process.cwd(), { prefix: "t3-eas-record-" }),
  Layer.succeed(SecretResolver.SecretResolver, {
    label: (provider: string) => Effect.succeed(provider),
    read: (references: ReadonlyArray<unknown>) =>
      Effect.succeed(references.map(() => undefined)),
    invalidate: () => Effect.void,
  } as never),
).pipe(Layer.provideMerge(NodeServices.layer));

it.effect("records what each call sends and what each answer means", () =>
  Effect.gen(function* () {
    const sent: Array<any> = [];
    const operations: Array<unknown> = [];
    const answers: Array<unknown> = [];
    let next: Answer = {};
    const http = fakeExpo(() => next, sent);
    const expo = makeExpoApi(http, yield* credential);
    const calls = {
      create: expo.create({
        appId: APP_ID,
        platform: "ios",
        name: "T3 Code · Expo Simulators · 00abc0",
        maxRunTimeMinutes: 25,
        maxIdleTimeMinutes: 5,
      }),
      session: expo.session("session-1"),
      active: expo.activeSessions(APP_ID),
      stop: expo.stop("session-1"),
    };
    const good: Record<keyof typeof calls, Answer> = {
      create: {
        body: { data: { deviceRunSession: { createDeviceRunSession: { id: "session-1" } } } },
      },
      session: { body: session("IN_PROGRESS", remoteConfig(true)) },
      active: {
        body: {
          data: {
            app: {
              byId: {
                deviceRunSessionsPaginated: {
                  edges: [{ node: { id: "a", status: "NEW", name: "n" } }],
                },
              },
            },
          },
        },
      },
      stop: {
        body: {
          data: {
            deviceRunSession: {
              ensureDeviceRunSessionStopped: { id: "session-1", status: "STOPPED" },
            },
          },
        },
      },
    };
    for (const name of Object.keys(calls) as Array<keyof typeof calls>) {
      sent.length = 0;
      next = good[name];
      const result = yield* calls[name];
      operations.push({
        call: name,
        sent: sent[0],
        answer: good[name],
        result: JSON.parse(
          JSON.stringify(result, (key, value) =>
            Redacted.isRedacted(value) ? Redacted.value(value) : value,
          ),
        ),
      });
    }
    for (const { name, answer } of ANSWERS) {
      next = answer;
      const exit = yield* Effect.exit(calls.create);
      if (Exit.isSuccess(exit)) {
        answers.push({ name, answer, ok: exit.value });
        continue;
      }
      const error = yield* calls.create.pipe(Effect.flip);
      answers.push({
        name,
        answer,
        message: error.message,
        rejected: error.rejected === true,
        status: error.status ?? null,
      });
    }
    out.operations = operations;
    out.answers = answers;
  }).pipe(Effect.provide(services)),
);

const config = (overrides: Partial<EasDeviceHostConfig> = {}): EasDeviceHostConfig => ({
  kind: "eas",
  id: "eas",
  label: "Expo Simulators",
  appId: APP_ID,
  accessToken: "expo-token",
  maxSessionMinutes: 25,
  idleMinutes: 5,
  maxConcurrentSessions: 1,
  ...overrides,
});

const encode = (error: unknown) => {
  const schema =
    error instanceof DeviceHostUnavailableError
      ? DeviceHostUnavailableError
      : error instanceof DeviceBootError
        ? DeviceBootError
        : DeviceOperationError;
  return {
    wire: Schema.encodeSync(schema as never)(error as never) as unknown,
    message: (error as Error).message,
  };
};

it.live("records the errors a panel is shown", () =>
  Effect.gen(function* () {
    const errors: Record<string, unknown> = {};
    // Each host has its own record of sessions, or one scenario's leftovers
    // would count against the next one's limit.
    let hosts = 0;
    const makeHost = (
      answer: (operation: string, body: any) => Answer,
      overrides: Partial<EasDeviceHostConfig> = {},
    ) =>
      Effect.gen(function* () {
        const scope = yield* Scope.make();
        const http = fakeExpo(answer, []);
        const host = yield* EasDeviceHost.make(
          config({ id: `eas-${++hosts}`, ...overrides }),
        ).pipe(
          Effect.provideService(HttpClient.HttpClient, http),
          Effect.provideService(Scope.Scope, scope),
        );
        const ready = yield* host.ensureReady(() => Effect.void);
        const [ios] = (yield* ready.devices.list).devices;
        return { host, ready, ios: ios!, scope };
      });
    const ok = (operation: string, body: any): Answer => {
      if (operation === "T3CreateEasSimulatorSession")
        return {
          body: { data: { deviceRunSession: { createDeviceRunSession: { id: "session-1" } } } },
        };
      if (operation === "T3ActiveEasSimulatorSessions")
        return {
          body: { data: { app: { byId: { deviceRunSessionsPaginated: { edges: [] } } } } },
        };
      if (operation === "T3EasSimulatorSession")
        return { body: session("IN_PROGRESS", remoteConfig(true)) };
      return {
        body: {
          data: {
            deviceRunSession: {
              ensureDeviceRunSessionStopped: { id: body.variables.id, status: "STOPPED" },
            },
          },
        },
      };
    };
    const preview = (operation: string, body: any): Answer =>
      operation === "unknown" ? { body: { device: "UDID-1" } } : ok(operation, body);

    {
      const { ready, ios, scope } = yield* makeHost(preview);
      yield* ready.devices.boot(ios);
      errors.limit = encode(yield* ready.devices.boot(ios).pipe(Effect.flip));
      yield* Scope.close(scope, Exit.void);
    }
    {
      const { ready, ios, scope } = yield* makeHost((operation, body) =>
        operation === "T3StopEasSimulatorSession"
          ? { status: 502, raw: "bad gateway" }
          : preview(operation, body),
      );
      yield* ready.devices.boot(ios);
      errors.shutdown = encode(
        yield* ready.devices.shutdown({ id: "session-1", platform: "ios" }).pipe(Effect.flip),
      );
      errors.screenshotGone = encode(
        yield* ready.devices.screenshot({ ...ios, id: "gone" }).pipe(Effect.flip),
      );
      errors.agentGone = encode(yield* ready.devices.agentEndpoint!("gone").pipe(Effect.flip));
      yield* Scope.close(scope, Exit.void);
    }
    {
      const { ready, ios, scope } = yield* makeHost((operation, body) =>
        operation === "T3CreateEasSimulatorSession"
          ? {
              body: {
                errors: [errorOf("Device run sessions are not enabled.", { errorType: "USER" })],
                data: null,
              },
            }
          : preview(operation, body),
      );
      errors.refused = encode(yield* ready.devices.boot(ios).pipe(Effect.flip));
      yield* Scope.close(scope, Exit.void);
    }
    {
      const { ready, ios, scope } = yield* makeHost((operation, body) =>
        operation === "T3CreateEasSimulatorSession"
          ? { status: 502, raw: "bad gateway" }
          : preview(operation, body),
      );
      errors.uncertain = encode(yield* ready.devices.boot(ios).pipe(Effect.flip));
      errors.uncertainLimit = encode(yield* ready.devices.boot(ios).pipe(Effect.flip));
      yield* Scope.close(scope, Exit.void);
    }
    {
      const { ready, ios, scope } = yield* makeHost(preview, { appId: undefined });
      errors.noProject = encode(yield* ready.devices.boot(ios).pipe(Effect.flip));
      yield* Scope.close(scope, Exit.void);
    }
    {
      const { ready, ios, scope } = yield* makeHost((operation, body) =>
        operation === "T3EasSimulatorSession"
          ? { body: session("ERRORED", null) }
          : preview(operation, body),
      );
      errors.ended = encode(yield* ready.devices.boot(ios).pipe(Effect.flip));
      yield* Scope.close(scope, Exit.void);
    }
    {
      const { ready, ios, scope } = yield* makeHost((operation, body) =>
        operation === "T3EasSimulatorSession"
          ? { body: session("IN_PROGRESS", remoteConfig(false)) }
          : preview(operation, body),
      );
      errors.noPreview = encode(yield* ready.devices.boot(ios).pipe(Effect.flip));
      yield* Scope.close(scope, Exit.void);
    }
    out.errors = errors;
  }).pipe(Effect.scoped, Effect.provide(services)),
);

const ID_A = "d763fcb8-d37c-41ea-a773-b54a0ab4a454";
const ID_B = "54d70eaf-b0a3-477a-a9cd-2cf81a5c84c9";
const appJson = (id: string) => JSON.stringify({ expo: { extra: { eas: { projectId: id } } } });
const ts = (body: string) => `export default ({ config }) => (${body});`;
const lit = (id: string) => `{ extra: { eas: { projectId: "${id}" } } }`;

const PROJECTS: ReadonlyArray<Record<string, string>> = [
  {},
  { "README.md": "no app" },
  { "app.json": appJson(ID_A) },
  { "app.json": JSON.stringify({ extra: { eas: { projectId: ID_A } } }) },
  { "app.json": appJson(ID_A.toUpperCase()) },
  { "app.json": appJson("not-a-uuid") },
  { "app.json": "{ // comment\n}" },
  { "app.json": "{}" },
  { "app.json": "[]" },
  { "app.json": "null" },
  { "app.json": '{"expo": null}' },
  { "app.json": '{"expo": {}, "extra": {"eas": {"projectId": "' + ID_A + '"}}}' },
  { "app.json": '{"extra": null}' },
  { "app.json": '{"extra": {"eas": {"projectId": 5}}}' },
  { "app.json": '{"expo": {"name": "x", "extra": {"other": true}}}' },
  { "app.config.json": appJson(ID_A), "app.json": appJson(ID_B) },
  { "app.config.ts": `export default ${lit(ID_A)};` },
  { "app.config.mjs": `export default { extra: { eas: { projectId: '${ID_A}' } } };` },
  { "app.config.cjs": `module.exports = { extra: { eas: { projectId: \`${ID_A}\` } } };` },
  { "app.config.ts": `export default { extra: { eas: { "projectId": "${ID_A}" } } };` },
  { "app.config.ts": `const projectId = "${ID_A}";\nexport default { extra: { eas: { projectId } } };` },
  { "app.config.ts": `export default { extra: { eas: { projectId: process.env.ID } } };` },
  { "app.config.ts": "export default { extra: { eas: { projectId: `${process.env.ID}` } } };" },
  { "app.config.ts": `export default { extra: { eas: { projectId: "${ID_A}" /* c */ } } };` },
  { "app.config.ts": `export default { extra: { eas: { projectId: "${ID_A}" // c\n } } };` },
  { "app.config.ts": `export default { extra: { eas: { projectId: "${ID_A}" || "${ID_B}" } } };` },
  { "app.config.ts": `export default { extra: { eas: { projectId: "${ID_A}" } } }; delete x.y;` },
  { "app.config.ts": `const c = require("./c"); export default ${lit(ID_A)};` },
  { "app.config.ts": `import("./c"); export default ${lit(ID_A)};` },
  {
    "app.config.ts": `/** @type {import('expo/config').ConfigContext} */\nexport default ${lit(ID_A)};`,
  },
  { "app.config.ts": `export default ${lit(ID_A)}; Object.assign(c, d);` },
  { "app.config.ts": `export default ${lit(ID_A)}; c.extra = {};` },
  { "app.config.ts": `export default ${lit(ID_A)}; c["eas"] = {};` },
  { "app.config.ts": `export default ${lit(ID_A)}; c.extra == 1;` },
  { "app.config.ts": `export default { extra: { eas: { projectId: "${ID_A}", ...more } } };` },
  { "app.config.ts": `export default { extra: { eas: { ...more, projectId: "${ID_A}" } } };` },
  { "app.config.ts": `export default { extra: { eas: { projectId: "my-app" } } };` },
  { "app.config.ts": `export default { name: "x" };` },
  { "app.config.ts": `export default { name: "x" };`, "app.json": appJson(ID_A) },
  { "app.config.ts": ts("config"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, name: 'x' }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, extra: {} }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, extra: { ...config.extra } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, extra: { ...config } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, extra }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, extra: makeExtra() }"), "app.json": appJson(ID_A) },
  {
    "app.config.ts": ts(
      "{ ...config, extra: { ...config.extra, eas: { ...config.extra.eas, a: 1 } } }",
    ),
    "app.json": appJson(ID_A),
  },
  { "app.config.ts": ts("{ ...config, extra: { ...config.extraThing } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, ...config.preview }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, ios: { ...config.ios } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, expo: { ...config.expo } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, ...other }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...(config), ...(config.extra) }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config$ }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...configé }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config.a, b: { ...config.b } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, 'extra': { ...config['extra'] } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, plugins: [...config.plugins] }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, extra: { ...config?.extra, eas: { ...config?.extra?.eas } } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": "x".repeat(256 * 1024 + 1) },
  { "app.config.ts": "projectId ".repeat(33) },
  { "app.config.ts": `export default ${lit(ID_A)};`, "app.config.js": `export default ${lit(ID_B)};` },
  { "apps/mobile/app.json": appJson(ID_A) },
  { "packages/mobile/app.json": appJson(ID_A) },
  { "apps/one/app.json": appJson(ID_A), "apps/two/app.json": appJson(ID_B) },
  { "apps/one/app.json": appJson(ID_A), "packages/two/app.json": appJson(ID_A) },
  { "apps/one/app.json": appJson(ID_A), "apps/two/app.config.ts": "export default { extra: { eas: { projectId: x } } };" },
  { "app.json": appJson(ID_A), "apps/README.md": "hi", "apps/empty/x": "" },
  { "apps/one/nested/app.json": appJson(ID_A) },
  { "app.json": `\ufeff${appJson(ID_A)}` },
  { "app.config.ts": `\ufeffexport default ${lit(ID_A)};` },
  { "app.config.ts": ts("{ ...config, 'ios' : [ ...config.ios ] }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, a: [1, ...config.ios] }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, 1ios: { ...config.ios } }"), "app.json": appJson(ID_A) },
  { "app.config.ts": ts("{ ...config, ios: { ...config.android } }"), "app.json": appJson(ID_A) },
];

it.effect("records which project id each workspace names", () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const projects: Array<unknown> = [];
    for (const files of PROJECTS) {
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-eas-project-" });
      for (const [file, content] of Object.entries(files)) {
        yield* fs.makeDirectory(path.dirname(path.join(root, file)), { recursive: true });
        yield* fs.writeFileString(path.join(root, file), content);
      }
      projects.push({ files, id: Option.getOrNull(yield* findEasProjectId(root)) });
    }
    out.projects = projects;
    NodeFS.writeFileSync(process.env.TALIA_OUT!, `${JSON.stringify(out, null, 1)}\n`);
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);

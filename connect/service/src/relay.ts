// The account service itself, as it is deployed (`../src/runtime.ts` with its database, its checks and
// its clean-up), put together for this machine: only what lies outside of it is a stand-in. The way it
// is put together follows T3's own test kit (testkit/story/Boundaries.ts, MIT, see ../LICENSE-UPSTREAM).
import * as Crypto from "node:crypto";

import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FetchHttpClient from "effect/http/FetchHttpClient";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpEffect from "effect/http/HttpEffect";
import * as HttpMiddleware from "effect/http/HttpMiddleware";
import type * as HttpServerRequest from "effect/http/HttpServerRequest";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Redacted from "effect/Redacted";
import * as Result from "effect/Result";
import * as Scope from "effect/Scope";
import type * as SqlClient from "effect/sql/SqlClient";
import * as Stream from "effect/Stream";

import * as AccountEmails from "../src/accounts/AccountEmails.ts";
import * as AgentActivityPublisher from "../src/agentActivity/AgentActivityPublisher.ts";
import * as ApnsDeliveryQueue from "../src/agentActivity/ApnsDeliveryQueue.ts";
import * as FcmDeliveryQueueSender from "../src/agentActivity/FcmDeliveryQueueSender.ts";
import * as IdentityProvider from "../src/auth/IdentityProvider.ts";
import * as RelayConfiguration from "../src/Config.ts";
import * as HostRequests from "../src/environments/HostRequests.ts";
import * as ManagedEndpointReleaseQueue from "../src/environments/ManagedEndpointReleaseQueue.ts";
import * as HookForwarder from "../src/hooks/HookForwarder.ts";
import * as HookInbox from "../src/hooks/HookInbox.ts";
import * as HookInboxStore from "../src/hooks/HookInboxStore.ts";
import * as Upstream from "../src/hooks/upstream.ts";
import { ConnectClosed } from "../src/http/ConnectClosed.ts";
import * as MobileTelemetry from "../src/mobileTelemetry/MobileTelemetry.ts";
import * as RelayRuntime from "../src/runtime.ts";
import * as WebPushSigner from "../src/webPush/WebPushSigner.ts";
import * as PGliteRelayDb from "../testkit/PGliteRelayDb.ts";
import type { Cloudflare } from "./cloudflare.ts";
import type { Handler } from "./http.ts";

export interface RelaySettings {
  readonly issuer: string;
  readonly clerkSecretKey: string;
  readonly clerkPublishableKey: string;
  readonly clerkJwtAudience: string;
  readonly clerkWebhookSecret: string;
  readonly clerkClientId: string;
  readonly clerkAppClientId: string;
  readonly pageOrigin: string | undefined;
  readonly pushKey: string;
  readonly domain: string;
  readonly namespace: string;
  /** Mutable, as the control address changes them while the service runs. */
  readonly switches: { closed: boolean; maximumTunnels: number };
}

/** A fixed window, as Cloudflare's rate limiter counts. */
const rateLimiter = ({
  limit,
  periodSeconds,
}: {
  readonly limit: number;
  readonly periodSeconds: number;
}) => {
  let windowStart = 0;
  let counts = new Map<string, number>();
  return (key: string) =>
    Effect.sync(() => {
      const window = Math.floor(Date.now() / (periodSeconds * 1_000));
      if (window !== windowStart) {
        windowStart = window;
        counts = new Map();
      }
      const count = (counts.get(key) ?? 0) + 1;
      counts.set(key, count);
      return count <= limit;
    });
};

const UNREACHABLE = new Set([502, 503, 504, Upstream.TUNNEL_OFFLINE_STATUS]);
const BUSY = new Set([429, 500]);

/** The held webhooks. Each inbox is a small SQLite database, as in Cloudflare's durable objects. */
const makeInboxes = Effect.gen(function* () {
  const scope = yield* Effect.scope;
  const client = yield* HttpClient.HttpClient;
  const stores = new Map<string, Context.Context<SqlClient.SqlClient>>();
  const store = (key: string) =>
    Effect.gen(function* () {
      const existing = stores.get(key);
      if (existing) return existing;
      const built = yield* Layer.build(NodeSqliteClient.layer({ filename: ":memory:" }));
      yield* HookInboxStore.migrate.pipe(Effect.provide(built));
      stores.set(key, built);
      return built;
    }).pipe(Effect.provideService(Scope.Scope, scope), Effect.orDie);
  const within = <A, E>(key: string, effect: Effect.Effect<A, E, SqlClient.SqlClient>) =>
    Effect.flatMap(store(key), (built) => effect.pipe(Effect.provide(built), Effect.orDie));

  const deliver = (baseUrl: string, hook: HookInboxStore.HeldHook) =>
    Upstream.sendUpstream(baseUrl, hook).pipe(
      Effect.result,
      Effect.map((result): HookInboxStore.DeliveryOutcome => {
        if (Result.isFailure(result) || Option.isNone(result.success)) return "unreachable";
        const { status } = result.success.value;
        return UNREACHABLE.has(status) ? "unreachable" : BUSY.has(status) ? "busy" : "delivered";
      }),
      Effect.provideService(HttpClient.HttpClient, client),
    );
  return {
    service: HookInbox.HookInbox.of({
      hold: ({ endpointKey, baseUrl, hook }) =>
        Effect.map(
          within(endpointKey, HookInboxStore.hold(hook, baseUrl)),
          (dueAt) => dueAt !== null,
        ),
      wake: ({ endpointKey, baseUrl }) => within(endpointKey, HookInboxStore.wake(baseUrl)),
      clear: ({ endpointKey }) => Effect.asVoid(within(endpointKey, HookInboxStore.clear)),
    }),
    deliverDue: Effect.suspend(() =>
      Effect.forEach([...stores.keys()], (key) => within(key, HookInboxStore.deliverDue(deliver)), {
        discard: true,
      }),
    ),
  };
});

export const makeRelay = Effect.fn("local.makeRelay")(function* (
  settings: RelaySettings,
  cloudflare: Cloudflare,
  /** Every request the service makes itself goes through this. */
  fetchOutside: (request: Request) => Promise<Response>,
) {
  const { privateKey, publicKey } = Crypto.generateKeyPairSync("ed25519", {
    privateKeyEncoding: { type: "pkcs8", format: "pem" },
    publicKeyEncoding: { type: "spki", format: "pem" },
  });
  const configuration = {
    relayIssuer: settings.issuer,
    apns: null,
    apnsDeliveryJobSigningSecret: Redacted.make(Crypto.randomBytes(32).toString("hex")),
    clerkSecretKey: Redacted.make(settings.clerkSecretKey),
    clerkPublishableKey: settings.clerkPublishableKey,
    clerkJwtAudience: settings.clerkJwtAudience,
    cliOAuthClientId: settings.clerkClientId,
    appOAuthClientId: settings.clerkAppClientId,
    pageOrigin: settings.pageOrigin,
    webPushKey: Redacted.make(settings.pushKey),
    clerkWebhookSigningSecret: Redacted.make(settings.clerkWebhookSecret),
    cloudMintPrivateKey: Redacted.make(privateKey),
    cloudMintPublicKey: publicKey,
    managedEndpointBaseDomain: settings.domain,
    managedEndpointNamespace: settings.namespace,
    managedEndpointCleanupMode: "enabled",
    legacyManagedEndpointCleanupMode: "enabled",
    get maximumTunnels() {
      return settings.switches.maximumTunnels;
    },
  } satisfies RelayConfiguration.RelayConfiguration["Service"];

  const database = yield* PGliteRelayDb.makePgliteRelayDb;
  const layerHttp = FetchHttpClient.layer.pipe(
    Layer.provide(
      Layer.succeed(FetchHttpClient.Fetch, ((input: RequestInfo | URL, init?: RequestInit) =>
        fetchOutside(new Request(input, init))) as typeof globalThis.fetch),
    ),
  );
  const inboxes = yield* makeInboxes.pipe(Effect.provide(layerHttp));

  const releases: Array<unknown> = [];
  const layerQueues = Layer.mergeAll(
    Layer.succeed(
      ManagedEndpointReleaseQueue.ManagedEndpointReleaseQueueSender,
      ManagedEndpointReleaseQueue.ManagedEndpointReleaseQueueSender.of({
        sendBatch: (jobs) => Effect.sync(() => void releases.push(...jobs)),
      }),
    ),
    // Messages to phones are switched off, so nothing arrives here.
    Layer.succeed(
      ApnsDeliveryQueue.ApnsDeliveryQueueSender,
      ApnsDeliveryQueue.ApnsDeliveryQueueSender.of({ send: () => Effect.void }),
    ),
    Layer.succeed(
      FcmDeliveryQueueSender.FcmDeliveryQueueSender,
      FcmDeliveryQueueSender.FcmDeliveryQueueSender.of({ send: () => Effect.void }),
    ),
  );
  const runtime = yield* Layer.build(
    RelayRuntime.layerRelayRuntime.pipe(
      Layer.provideMerge(cloudflare.layerClients),
      Layer.provideMerge(
        Layer.mergeAll(
          Layer.succeed(HookInbox.HookInbox, inboxes.service),
          AccountEmails.layerOff,
          layerQueues,
        ),
      ),
      Layer.provideMerge(IdentityProvider.layerClerk),
      Layer.provideMerge(layerHttp),
      Layer.provideMerge(database.layer),
      Layer.provideMerge(Layer.succeed(RelayConfiguration.RelayConfiguration, configuration)),
    ),
  );
  const layerApp = RelayRuntime.layerRelayHttpApp.pipe(
    Layer.provide(
      Layer.mergeAll(
        Layer.succeed(HostRequests.HostRequestRateLimiter, {
          allowCreate: rateLimiter(HostRequests.HOST_REQUEST_CREATE_RATE_LIMIT),
        }),
        Layer.succeed(AgentActivityPublisher.AgentActivityPublishRateLimiter, {
          allow: rateLimiter(AgentActivityPublisher.AGENT_ACTIVITY_PUBLISH_RATE_LIMIT),
        }),
        Layer.succeed(WebPushSigner.WebPushSignatureRateLimiter, {
          allow: rateLimiter(WebPushSigner.WEB_PUSH_SIGNATURE_RATE_LIMIT),
        }),
        Layer.succeed(HookForwarder.HookRateLimiter, {
          allowHook: rateLimiter(HookForwarder.RELAY_HOOK_RATE_LIMIT),
          allowEndpoint: rateLimiter(HookForwarder.RELAY_HOOK_ENDPOINT_RATE_LIMIT),
        }),
        MobileTelemetry.layerOff,
      ),
    ),
    Layer.provide(Layer.succeedContext(runtime)),
  );
  const httpEffect = yield* RelayRuntime.makeRelayHttpEffect(layerApp).pipe(
    Effect.provide(NodeServices.layer),
  );
  const outer = Context.add(
    yield* Effect.context<never>(),
    HttpMiddleware.TracerDisabledWhen,
    () => true,
  );
  const web = HttpEffect.toWebHandlerWith<never, HttpServerRequest.HttpServerRequest | Scope.Scope>(
    outer,
  )(
    httpEffect.pipe(
      Effect.provideService(ConnectClosed, () => settings.switches.closed),
      Effect.provide(runtime),
    ),
  );
  const handler: Handler = (request) => {
    // Cloudflare names the caller's address, and the service counts new machines by it.
    const headers = new Headers(request.headers);
    headers.set("cf-connecting-ip", "198.51.100.7");
    return web(new Request(request, { headers }));
  };

  /** The same work as the deployed service's two timers and its queue. */
  const timers = Effect.gen(function* () {
    yield* RelayRuntime.runRelayCronPrune;
    yield* RelayRuntime.runRelayCronAccountDeletions;
    yield* RelayRuntime.runRelayCronTunnelLeftovers;
    yield* RelayRuntime.runRelayCronTunnelReaper;
    const batch = releases.splice(0);
    if (batch.length > 0) {
      yield* ManagedEndpointReleaseQueue.processBatch(
        Stream.fromIterable(
          batch.map((body, index) => ({
            id: `release-${index}`,
            timestamp: new Date(),
            body,
            attempts: 1,
            ack: () => {},
            retry: () => void releases.push(body),
          })),
        ),
      );
    }
    yield* inboxes.deliverDue;
  }).pipe(Effect.provide(runtime));

  return { handler, timers };
});

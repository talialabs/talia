// Upstream's own `GET /ws` route (`makeWsRoute` in apps/server/src/ws.ts),
// serving the toy methods of ./toy.mjs on the same Node HTTP server settings
// as apps/server/src/server.ts. Only authentication, the session store and
// analytics are replaced. Everything on the wire is upstream's code: the
// protocol check, ack-window negotiation, output window, frame parts,
// heartbeat, session revocation and permessage-deflate.
import * as NodeHttp from "node:http";

import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as HttpRouter from "effect/http/HttpRouter";
import * as HttpServer from "effect/http/HttpServer";
import { RpcServer } from "effect/rpc";

import * as EnvironmentAuth from "upstream:apps/server/src/auth/EnvironmentAuth.ts";
import * as SessionStore from "upstream:apps/server/src/auth/SessionStore.ts";
import * as AnalyticsService from "upstream:apps/server/src/telemetry/AnalyticsService.ts";
import { makeWsRoute, WS_RPC_SERVER_OPTIONS } from "upstream:apps/server/src/ws.ts";

import { group, makeHandlers } from "./toy.mjs";

/** Starts the server on a free port and resolves with `{ port, close }`. */
export const startReferenceServer = () =>
  new Promise((resolve, reject) => {
    // Resolves the invalidation of the connection opened last.
    let revoke = () => {};
    const handlers = makeHandlers(() => revoke());

    const services = Layer.mergeAll(
      Layer.succeed(EnvironmentAuth.EnvironmentAuth, {
        authenticateWebSocketUpgrade: (request) =>
          Effect.succeed({
            sessionId: "session-1",
            // `?subject=desktop-bootstrap` asks for what upstream does with the
            // desktop app's own session.
            subject:
              new URL(request.url, "http://localhost").searchParams.get("subject") ?? "test",
            method: "bearer-access-token",
            scopes: [],
          }),
      }),
      Layer.succeed(SessionStore.SessionStore, {
        markConnected: () => Effect.void,
        markDisconnected: () => Effect.void,
        awaitInvalidation: () =>
          Effect.callback((resume) => {
            revoke = () => resume(Effect.void);
          }),
      }),
      Layer.succeed(AnalyticsService.AnalyticsService, {
        record: () => Effect.void,
        recordOwners: () => Effect.void,
        flush: Effect.void,
      }),
    );

    const route = makeWsRoute(() =>
      RpcServer.make(group, WS_RPC_SERVER_OPTIONS).pipe(Effect.provide(handlers)),
    );

    let close;
    const closed = new Promise((done) => {
      close = done;
    });
    const program = Effect.gen(function* () {
      const server = yield* HttpServer.HttpServer;
      resolve({ port: server.address.port, close });
      yield* Effect.promise(() => closed);
    }).pipe(
      Effect.provide(
        HttpRouter.serve(route, { disableListenLog: true, disableLogger: true }).pipe(
          Layer.provideMerge(
            NodeHttpServer.layer(NodeHttp.createServer, {
              host: "127.0.0.1",
              port: 0,
              websocket: { perMessageDeflate: true },
            }),
          ),
          Layer.provide(services),
        ),
      ),
      Effect.scoped,
    );
    Effect.runPromise(program).catch(reject);
  });

if (import.meta.main) {
  const { port } = await startReferenceServer();
  console.log(`LISTENING ${port}`);
}

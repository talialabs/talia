// Starts the whole account service on this machine: the real service with a real database in memory, and
// stand-ins for Clerk and Cloudflare. Everything listens on 127.0.0.1, nothing reaches the internet.
// Started by ../local, which also says what the options mean.
import * as ChildProcess from "node:child_process";
import * as Crypto from "node:crypto";
import * as Fs from "node:fs";
import * as Os from "node:os";
import * as Path from "node:path";
import { parseArgs } from "node:util";

import type { Listener, Tls } from "./http.ts";
import { makePushKey } from "./pushKey.ts";

const { values: options } = parseArgs({
  options: {
    tls: { type: "boolean", default: false },
    "needs-connector": { type: "boolean", default: false },
    closed: { type: "boolean", default: false },
    "max-tunnels": { type: "string", default: "900" },
    port: { type: "string", default: "0" },
    redirect: { type: "string", multiple: true, default: [] },
    "access-token-seconds": { type: "string", default: "86400" },
    "device-interval": { type: "string", default: "1" },
    "page-origin": { type: "string" },
    "until-stdin-closes": { type: "boolean", default: false },
  },
});
const number = (name: "max-tunnels" | "port" | "access-token-seconds" | "device-interval") => {
  const value = Number(options[name]);
  if (!Number.isInteger(value) || value < 0) throw new Error(`--${name} needs a whole number.`);
  return value;
};

const DOMAIN = "connect.test";
const NAMESPACE = "local";
const CLIENT_ID = "local-connect";
const JWT_TEMPLATE = "relay";
const JWT_AUDIENCE = "talia-connect-local";
const APP_CLIENT_ID = "local-app";
const REDIRECT = "http://127.0.0.1:34338/callback";
const APP_REDIRECTS = [34338, 34339, 34340].map((port) => `http://127.0.0.1:${port}/callback`);

// Standard output carries one line only, the addresses; the service's log goes to standard error.
console.log = console.error;
console.info = console.error;
console.debug = console.error;

// Clerk's library reports its use to Clerk when the key is a test key.
process.env["CLERK_TELEMETRY_DISABLED"] = "1";

// The stand-ins have to be there before Clerk's library is loaded, as it keeps the `fetch` it finds.
// From here on nothing in this process can reach another computer through it.
let clerkBackend: (request: Request) => Promise<Response> = () =>
  Promise.reject(new Error("not started"));
globalThis.fetch = async (input, init) => {
  const request = new Request(input as RequestInfo, init);
  const { origin } = new URL(request.url);
  if (origin === "https://api.clerk.com") return await clerkBackend(request);
  throw new Error(
    `The local service reaches nothing outside this machine, and was asked for ${origin}.`,
  );
};
const { listen, serve, json } = await import("./http.ts");
const { makeClerk } = await import("./clerk.ts");
const { makeCloudflare, requestThroughEdge } = await import("./cloudflare.ts");
const { makeRelay } = await import("./relay.ts");
const Effect = await import("effect/Effect");
const Exit = await import("effect/Exit");
const Scope = await import("effect/Scope");

const scratch = Fs.mkdtempSync(Path.join(Os.tmpdir(), "talia-connect-local-"));
/** A certificate of its own for this run; its key never leaves this process's private folder. */
const makeTls = (): Tls & { readonly caFile: string } => {
  const keyFile = Path.join(scratch, "key.pem");
  const caFile = Path.join(scratch, "ca.pem");
  ChildProcess.execFileSync(
    "openssl",
    [
      ...[
        "req",
        "-x509",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:prime256v1",
        "-nodes",
        "-days",
        "2",
      ],
      ...["-subj", "/CN=talia connect local", "-keyout", keyFile, "-out", caFile],
      ...["-addext", `subjectAltName=IP:127.0.0.1,DNS:localhost,DNS:${DOMAIN},DNS:*.${DOMAIN}`],
    ],
    { stdio: "ignore" },
  );
  return { key: Fs.readFileSync(keyFile, "utf8"), cert: Fs.readFileSync(caFile, "utf8"), caFile };
};

const listeners: Array<Listener> = [];
const scope = Effect.runSync(Scope.make());
let timer: NodeJS.Timeout | undefined;
let stopping = false;
const stop = async (code: number) => {
  if (stopping) return;
  stopping = true;
  clearInterval(timer);
  await Promise.all(listeners.map((listener) => listener.close()));
  await Effect.runPromise(Scope.close(scope, Exit.void)).catch(() => {});
  Fs.rmSync(scratch, { recursive: true, force: true });
  process.exit(code);
};
process.on("SIGTERM", () => void stop(0));
process.on("SIGINT", () => void stop(0));
if (options["until-stdin-closes"]) process.stdin.on("end", () => void stop(0)).resume();

const start = async () => {
  const tls = options.tls ? makeTls() : undefined;
  const keep = async (listener: Promise<Listener>) => {
    const open = await listener;
    listeners.push(open);
    return open;
  };

  // Clerk. Its address is in the publishable key, which a machine reads.
  const secretKey = `sk_test_${Crypto.randomBytes(16).toString("hex")}`;
  let clerkUrl = "";
  const clerk = makeClerk({
    frontendUrl: () => clerkUrl,
    secretKey,
    cli: { id: CLIENT_ID, redirectUris: [REDIRECT, ...options.redirect], deviceGrant: true },
    app: { id: APP_CLIENT_ID, redirectUris: APP_REDIRECTS, deviceGrant: false },
    jwtTemplate: JWT_TEMPLATE,
    jwtAudience: JWT_AUDIENCE,
    accessTokenSeconds: number("access-token-seconds"),
    deviceIntervalSeconds: number("device-interval"),
  });
  clerkBackend = clerk.backend;
  const clerkListener = await keep(serve(withCors(clerk.frontend), { tls }));
  clerkUrl = clerkListener.url;
  const publishableKey = `pk_test_${Buffer.from(`${new URL(clerkUrl).host}$`).toString("base64")}`;

  // Cloudflare.
  const cloudflare = makeCloudflare({ needsConnector: options["needs-connector"] });
  const edge = await keep(listen(cloudflare.onRequest, { tls, onUpgrade: cloudflare.onUpgrade }));
  // The service's own requests take a second, plain door to the same edge.
  const innerEdge = await keep(listen(cloudflare.onRequest));

  // The service needs its own address before it exists, so the listener asks for the handler late.
  let handler: (request: Request) => Promise<Response> | Response = () =>
    new Response(null, { status: 503 });
  const relayListener = await keep(
    serve((request) => handler(request), { tls, port: number("port") }),
  );
  const switches = { closed: options.closed, maximumTunnels: number("max-tunnels") };
  const webhookKey = Crypto.randomBytes(24);
  const relay = await Effect.runPromise(
    makeRelay(
      {
        issuer: relayListener.url,
        clerkSecretKey: secretKey,
        clerkPublishableKey: publishableKey,
        clerkJwtAudience: JWT_AUDIENCE,
        clerkClientId: CLIENT_ID,
        clerkAppClientId: APP_CLIENT_ID,
        clerkWebhookSecret: `whsec_${webhookKey.toString("base64")}`,
        pageOrigin: options["page-origin"],
        pushKey: makePushKey(),
        domain: DOMAIN,
        namespace: NAMESPACE,
        switches,
      },
      cloudflare,
      (request) => requestThroughEdge(request, { port: innerEdge.port, domain: DOMAIN }),
    ).pipe(Effect.provideService(Scope.Scope, scope)),
  );
  handler = relay.handler;
  const runTimers = () => Effect.runPromise(relay.timers);
  timer = setInterval(
    () => void runTimers().catch((error: unknown) => console.error("[local] timers:", error)),
    60_000,
  );

  // What a test needs and no real service offers.
  const control = async (request: Request): Promise<Response> => {
    const { pathname } = new URL(request.url);
    if (request.method === "GET" && pathname === "/state") {
      return json({
        ...switches,
        tunnels: [...cloudflare.tunnels.values()].map(({ secret: _, ...tunnel }) => tunnel),
        dnsRecords: [...cloudflare.records.values()],
        cloudflareCalls: cloudflare.calls,
        users: [...clerk.users.values()],
      });
    }
    if (request.method !== "POST") return json({ error: "not found" }, 404);
    const text = await request.text();
    const input = (text === "" ? {} : JSON.parse(text)) as Record<string, unknown>;
    const string = (name: string) => (typeof input[name] === "string" ? input[name] : undefined);
    const user = clerk.person(string("user"));
    switch (pathname) {
      case "/users":
        return json(
          clerk.addUser({ id: string("id"), email: string("email"), name: string("name") }),
        );
      case "/session-token":
        return user
          ? json({
              token: clerk.sessionToken(user, {
                audience: string("audience"),
                seconds: typeof input["seconds"] === "number" ? input["seconds"] : undefined,
                origin: string("origin") ?? options["page-origin"],
              }),
            })
          : json({ error: "unknown user" }, 404);
      case "/oauth-token":
        return user
          ? json({
              token: clerk.oauthToken(
                { user, scopes: ["openid"], clientId: string("clientId") ?? CLIENT_ID },
                {
                  opaque: input["opaque"] === true,
                  ended:
                    input["ended"] === "revoked" || input["ended"] === "expired"
                      ? input["ended"]
                      : undefined,
                  issuer: string("issuer"),
                  type: string("type"),
                },
              ),
            })
          : json({ error: "unknown user" }, 404);
      case "/device": {
        const done = clerk.decideDevice({
          userCode: string("userCode") ?? "",
          approve: input["approve"] !== false,
          user: string("user"),
        });
        return done ? json({ ok: true }) : json({ error: "unknown code" }, 404);
      }
      case "/sign-out":
        if (!user) return json({ error: "unknown user" }, 404);
        clerk.signOut(user);
        return json({ ok: true });
      case "/delete-user": {
        // Clerk tells the service about a deleted account with a signed message; so does this.
        if (!user) return json({ error: "unknown user" }, 404);
        clerk.signOut(user);
        clerk.users.delete(user.id);
        const body = JSON.stringify({
          type: "user.deleted",
          data: { id: user.id, deleted: true, object: "user" },
        });
        const id = `msg_${Crypto.randomBytes(12).toString("hex")}`;
        const at = String(Math.floor(Date.now() / 1_000));
        const mac = Crypto.createHmac("sha256", webhookKey)
          .update(`${id}.${at}.${body}`)
          .digest("base64");
        const answer = await relay.handler(
          new Request(`${relayListener.url}/v1/webhooks/clerk`, {
            method: "POST",
            headers: {
              "content-type": "application/json",
              "svix-id": id,
              "svix-timestamp": at,
              "svix-signature": `v1,${mac}`,
            },
            body,
          }),
        );
        return json({ status: answer.status });
      }
      case "/connector": {
        const tunnel = cloudflare.connector(string("token") ?? "");
        if (!tunnel) return json({ error: "this tunnel token is not good" }, 401);
        cloudflare.setConnected(tunnel.id, input["connected"] !== false);
        return json({ tunnelId: tunnel.id, status: tunnel.status, ingress: tunnel.ingress });
      }
      case "/timers":
        await runTimers();
        return json({ ok: true });
      case "/switches":
        if (typeof input["closed"] === "boolean") switches.closed = input["closed"];
        if (typeof input["maximumTunnels"] === "number")
          switches.maximumTunnels = input["maximumTunnels"];
        return json(switches);
      default:
        return json({ error: "not found" }, 404);
    }
  };
  const controlListener = await keep(serve(control));

  process.stdout.write(
    `${JSON.stringify({
      ready: true,
      relayUrl: relayListener.url,
      clerk: {
        frontendUrl: clerkUrl,
        publishableKey,
        clientId: CLIENT_ID,
        jwtTemplate: JWT_TEMPLATE,
        jwtAudience: JWT_AUDIENCE,
        redirectUris: [REDIRECT, ...options.redirect],
        app: { clientId: APP_CLIENT_ID, redirectUris: APP_REDIRECTS },
        user: clerk.person(undefined),
      },
      edgeUrl: edge.url,
      domain: DOMAIN,
      pageOrigin: options["page-origin"] ?? null,
      controlUrl: controlListener.url,
      caFile: tls?.caFile ?? null,
      pid: process.pid,
    })}\n`,
  );
};

/** The page calls Clerk from another origin. */
function withCors(handler: (request: Request) => Promise<Response>) {
  return async (request: Request): Promise<Response> => {
    const origin = request.headers.get("origin");
    const response =
      request.method === "OPTIONS" && request.headers.has("access-control-request-method")
        ? new Response(null, { status: 204 })
        : await handler(request);
    if (origin === null) return response;
    const headers = new Headers(response.headers);
    headers.set("access-control-allow-origin", origin);
    headers.set("access-control-allow-headers", "authorization, content-type");
    headers.set("access-control-allow-methods", "GET, POST, OPTIONS");
    headers.set("vary", "origin");
    return new Response(response.body, { status: response.status, headers });
  };
}

start().catch(async (error: unknown) => {
  console.error("[local] could not start:", error);
  await stop(1);
});

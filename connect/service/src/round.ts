// One whole round against the local service, as a machine, a person's page and the desktop app would
// play it: sign in, link, list, connect, use, unlink. The machine is the one of T3's own test kit (its
// keys and its signatures), the messages are the ones that T3's server and web app send.
//
// Started by ../round, with the ready line of the local service as its only argument.
import * as Assert from "node:assert/strict";
import * as Crypto from "node:crypto";
import * as Http from "node:http";

import * as RelayJwt from "@t3tools/shared/relayJwt";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import * as RelayRuntime from "../src/runtime.ts";
import * as TestKit from "../testkit/story/Crypto.ts";
import { json, serve } from "./http.ts";
import { openPushToken } from "./pushKey.ts";

interface Ready {
  readonly relayUrl: string;
  readonly edgeUrl: string;
  readonly controlUrl: string;
  readonly domain: string;
  readonly pageOrigin: string | null;
  readonly clerk: {
    readonly frontendUrl: string;
    readonly publishableKey: string;
    readonly clientId: string;
    readonly redirectUris: ReadonlyArray<string>;
    readonly app: { readonly clientId: string; readonly redirectUris: ReadonlyArray<string> };
    readonly user: { readonly id: string; readonly email: string };
  };
}
const service = JSON.parse(process.argv[2] ?? "null") as Ready;
const seconds = () => Math.floor(Date.now() / 1_000);
const wait = (milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds));

let count = 0;
const step = async <A>(name: string, run: () => Promise<A>): Promise<A> => {
  const value = await run();
  console.log(`ok ${++count} - ${name}`);
  return value;
};

interface Answer {
  readonly status: number;
  // Test code: the shape is what the assertions say.
  // eslint-disable-next-line
  readonly body: any;
}
const send = async (
  method: string,
  url: string,
  input: { headers?: Record<string, string>; body?: unknown } = {},
): Promise<Answer> => {
  const form = input.body instanceof URLSearchParams;
  const response = await fetch(url, {
    method,
    redirect: "manual",
    headers: {
      ...(input.body === undefined
        ? {}
        : { "content-type": form ? "application/x-www-form-urlencoded" : "application/json" }),
      ...input.headers,
    },
    ...(input.body === undefined
      ? {}
      : { body: form ? String(input.body) : JSON.stringify(input.body) }),
  });
  const text = await response.text();
  let body: unknown = text;
  try {
    body = JSON.parse(text);
  } catch {
    // Not JSON: the text itself is what a step looks at.
  }
  return { status: response.status, body };
};
const expect = (answer: Answer, status: number) => {
  Assert.equal(
    answer.status,
    status,
    `expected ${status}, got ${answer.status}: ${JSON.stringify(answer.body)}`,
  );
  return answer.body;
};
const relay = (method: string, path: string, input?: Parameters<typeof send>[2]) =>
  send(method, `${service.relayUrl}${path}`, input);
const control = async (path: string, body?: unknown) =>
  expect(
    await send(body === undefined ? "GET" : "POST", `${service.controlUrl}${path}`, { body }),
    200,
  );

// ---- the machine -------------------------------------------------------------------------------

const RelayRequest = Schema.Struct({
  nonce: Schema.String,
  environmentId: Schema.String,
  sub: Schema.String,
});
const MintRequest = Schema.Struct({
  ...RelayRequest.fields,
  clientProofKeyThumbprint: Schema.String,
});

const makeMachine = async (label: string) => {
  const host = TestKit.makeTestHost();
  const issuer = `t3-env:${host.environmentId}`;
  const descriptor = {
    environmentId: host.environmentId,
    label,
    platform: { os: "linux", arch: "x64" },
    serverVersion: "0.0.0-round",
    capabilities: { repositoryIdentity: true },
  };
  const sign = (typ: string, lifetime: number, claims: Record<string, unknown>) =>
    Effect.runPromise(
      host.signJwt(
        {
          iss: issuer,
          sub: host.environmentId,
          aud: service.relayUrl,
          jti: Crypto.randomUUID(),
          iat: seconds(),
          exp: seconds() + lifetime,
          environmentId: host.environmentId,
          ...claims,
        },
        { typ },
      ),
    );
  let mintPublicKey = "";
  const verify = <A extends { readonly nonce: string }>(
    schema: Schema.Codec<A, unknown>,
    typ: string,
    token: string,
  ) =>
    Effect.runPromise(
      RelayJwt.verifyRelayJwt(schema, {
        token,
        publicKey: mintPublicKey,
        typ,
        issuer: service.relayUrl,
        audience: issuer,
      }).pipe(Effect.provide(RelayRuntime.layerWebcrypto)),
    );

  const asked: Array<{
    readonly path: string;
    readonly host: string | null;
    readonly scheme: string | null;
  }> = [];
  const listener = await serve(async (request) => {
    const { pathname } = new URL(request.url);
    asked.push({
      path: pathname,
      host: request.headers.get("host"),
      scheme: request.headers.get("x-forwarded-proto"),
    });
    if (pathname === "/api/t3-connect/health") {
      const { proof } = (await request.json()) as { readonly proof: string };
      const claims = await verify(RelayRequest, RelayJwt.RELAY_HEALTH_REQUEST_TYP, proof);
      const answer = {
        environmentId: host.environmentId,
        status: "online",
        descriptor,
        checkedAt: new Date().toISOString(),
      };
      return json({
        ...answer,
        proof: await sign(RelayJwt.RELAY_HEALTH_RESPONSE_TYP, 60, {
          ...answer,
          requestNonce: claims.nonce,
        }),
      });
    }
    if (pathname === "/api/t3-connect/mint-credential") {
      const { proof } = (await request.json()) as { readonly proof: string };
      const claims = await verify(MintRequest, RelayJwt.RELAY_MINT_REQUEST_TYP, proof);
      const credential = `boot-${Crypto.randomUUID()}`;
      const { clientProofKeyThumbprint, nonce: requestNonce } = claims;
      return json({
        credential,
        expiresAt: new Date((seconds() + 300) * 1_000).toISOString(),
        proof: await sign(RelayJwt.RELAY_MINT_RESPONSE_TYP, 300, {
          clientProofKeyThumbprint,
          requestNonce,
          credential,
        }),
      });
    }
    return new Response(`machine ${label} says ${pathname}`);
  });

  const link = async (bearer: string): Promise<Answer> => {
    const headers = { authorization: `Bearer ${bearer}` };
    const wants = {
      notificationsEnabled: false,
      liveActivitiesEnabled: false,
      managedTunnelsEnabled: true,
    };
    const { challenge } = expect(
      await relay("POST", "/v1/client/environment-link-challenges", { headers, body: wants }),
      200,
    );
    const hostname = `${host.environmentId}.example.test`;
    const proof = await sign(RelayJwt.RELAY_LINK_PROOF_TYP, 300, {
      challenge,
      descriptor,
      environmentPublicKey: host.publicKeyPem,
      endpoint: {
        httpBaseUrl: `https://${hostname}`,
        wsBaseUrl: `wss://${hostname}`,
        providerKind: "cloudflare_tunnel",
      },
      origin: { localHttpHost: "127.0.0.1", localHttpPort: listener.port },
      scopes: ["managed_tunnels"],
    });
    const linked = await relay("POST", "/v1/client/environment-links", {
      headers,
      body: { proof, ...wants },
    });
    if (linked.status === 200) mintPublicKey = linked.body.cloudMintPublicKey;
    return linked;
  };
  return { id: host.environmentId as string, label, asked, link, close: listener.close };
};

// ---- the person's page, or the app -------------------------------------------------------------

const makePage = () => {
  const key = TestKit.makeTestDpopKey();
  const proof = (method: string, path: string, accessToken?: string) =>
    key.signProof({
      method,
      url: `${service.relayUrl}${path}`,
      iat: seconds(),
      ...(accessToken ? { accessToken } : {}),
    });
  const exchange = async (subject: string, more: Record<string, string> = {}) => {
    const path = "/v1/client/dpop-token";
    const body = new URLSearchParams({
      grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
      subject_token: subject,
      subject_token_type: "urn:ietf:params:oauth:token-type:jwt",
      requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
      resource: service.relayUrl,
      scope: "environment:connect environment:status",
      client_id: "t3-web",
      ...more,
    });
    return await relay("POST", path, { headers: { dpop: proof("POST", path) }, body });
  };
  const call = (accessToken: string, path: string, body?: unknown) =>
    relay("POST", path, {
      headers: { authorization: `DPoP ${accessToken}`, dpop: proof("POST", path, accessToken) },
      body,
    });
  /** With the app's own token, and its key shown beside it. */
  const ask = (method: string, path: string, bearer: string) =>
    relay(method, path, {
      headers: { authorization: `Bearer ${bearer}`, dpop: proof(method, path, bearer) },
    });
  return { thumbprint: key.thumbprint, exchange, call, ask };
};

/** A request by a machine's public name, as a browser would send it. */
const throughEdge = (hostname: string, path: string) =>
  new Promise<{ readonly status: number; readonly text: string }>((resolve, reject) => {
    const edge = new URL(service.edgeUrl);
    Http.get(
      { host: edge.hostname, port: edge.port, path, headers: { host: hostname } },
      (answer) => {
        let text = "";
        answer.setEncoding("utf8").on("data", (chunk: string) => (text += chunk));
        answer.on("end", () => resolve({ status: answer.statusCode ?? 0, text }));
      },
    ).on("error", reject);
  });

// ---- the round ---------------------------------------------------------------------------------

const { clerk } = service;
const oauth = (path: string, form: Record<string, string>) =>
  send("POST", `${clerk.frontendUrl}/oauth/${path}`, {
    body: new URLSearchParams({ client_id: clerk.clientId, ...form }),
  });
const token = (form: Record<string, string>) => oauth("token", form);
const scope = "openid profile email offline_access";

/** Code with PKCE. Answers with what the token endpoint gave, and with a code that is still unused. */
const signIn = async (
  clientId: string,
  redirectUri: string,
  state: string = Crypto.randomUUID(),
) => {
  const verifier = Crypto.randomBytes(32).toString("base64url");
  const authorize = new URL("/oauth/authorize", clerk.frontendUrl);
  authorize.search = new URLSearchParams({
    client_id: clientId,
    response_type: "code",
    redirect_uri: redirectUri,
    scope,
    state,
    code_challenge: Crypto.createHash("sha256").update(verifier).digest("base64url"),
    code_challenge_method: "S256",
  }).toString();
  const ask = async () => {
    const answer = await fetch(authorize, { redirect: "manual" });
    Assert.equal(answer.status, 302);
    const back = new URL(answer.headers.get("location")!);
    Assert.equal(`${back.origin}${back.pathname}`, redirectUri);
    Assert.equal(back.searchParams.get("state"), state);
    const code = back.searchParams.get("code")!;
    return {
      ...{ grant_type: "authorization_code", client_id: clientId, code },
      ...{ redirect_uri: redirectUri, code_verifier: verifier },
    };
  };
  return { tokens: expect(await token(await ask()), 200), unused: await ask() };
};
const list = (accessToken: string) =>
  relay("GET", "/v1/environments", { headers: { authorization: `Bearer ${accessToken}` } });

/** The same token with another signature: as another instance of Clerk, or anybody, could make it. */
const signedByAnother = (accessToken: string) => {
  const signed = accessToken.split(".").slice(0, 2).join(".");
  const { privateKey } = Crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
  return `${signed}.${Crypto.sign("sha256", Buffer.from(signed), privateKey).toString("base64url")}`;
};
const machines: Array<Awaited<ReturnType<typeof makeMachine>>> = [];

const main = async () => {
  await step("the service is healthy and says who it is", async () => {
    expect(await relay("GET", "/health"), 200);
    Assert.equal(
      expect(await relay("GET", "/.well-known/oauth-authorization-server"), 200).issuer,
      service.relayUrl,
    );
    Assert.equal(
      Buffer.from(clerk.publishableKey.replace("pk_test_", ""), "base64").toString(),
      `${new URL(clerk.frontendUrl).host}$`,
    );
  });

  const signedIn = await step("a machine signs in in the browser (code with PKCE)", async () => {
    const { tokens, unused } = await signIn(clerk.clientId, clerk.redirectUris[0]!);
    expect(await token({ ...unused, code_verifier: "wrong" }), 400);
    // A wrong try uses the code up.
    expect(await token(unused), 400);
    return tokens;
  });
  const bearer = await step(
    "the sign-in is renewed, and the old refresh token is used up",
    async () => {
      const renewed = expect(
        await token({ grant_type: "refresh_token", refresh_token: signedIn.refresh_token }),
        200,
      );
      Assert.equal(
        expect(
          await token({ grant_type: "refresh_token", refresh_token: signedIn.refresh_token }),
          400,
        ).error,
        "invalid_grant",
      );
      const who = await send("GET", `${clerk.frontendUrl}/oauth/userinfo`, {
        headers: { authorization: `Bearer ${renewed.access_token}` },
      });
      Assert.deepEqual([expect(who, 200).sub, who.body.email], [clerk.user.id, clerk.user.email]);
      return renewed.access_token as string;
    },
  );
  await step(
    "a machine without a browser signs in with a code (device authorization)",
    async () => {
      const asked = expect(
        await send("POST", `${clerk.frontendUrl}/oauth/device_authorization`, {
          body: new URLSearchParams({ client_id: clerk.clientId, scope }),
        }),
        200,
      );
      const poll = () =>
        token({
          grant_type: "urn:ietf:params:oauth:grant-type:device_code",
          device_code: asked.device_code,
        });
      Assert.equal(expect(await poll(), 400).error, "authorization_pending");
      await control("/device", { userCode: asked.user_code, approve: true });
      await wait(asked.interval * 1_000);
      const granted = expect(await poll(), 200);
      expect(
        await relay("GET", "/v1/environments", {
          headers: { authorization: `Bearer ${granted.access_token}` },
        }),
        200,
      );
    },
  );

  await step("nobody gets in without a sign-in", async () => {
    expect(await relay("GET", "/v1/environments"), 401);
    expect(
      await relay("GET", "/v1/environments", { headers: { authorization: "Bearer oat_wrong" } }),
      401,
    );
    const other = await control("/session-token", { audience: "somebody-else" });
    expect(
      await relay("GET", "/v1/environments", {
        headers: { authorization: `Bearer ${other.token}` },
      }),
      401,
    );
  });

  await step("a page that is not ours cannot use a visitor's sign-in", async () => {
    // Clerk writes the page that asked into the token; a linked machine can serve such a page.
    Assert.ok(service.pageOrigin, "the round needs a service with --page-origin");
    const ask = async (origin?: string) => {
      const path = `/v1/client/sessions/sess_${clerk.user.id}/tokens/relay`;
      const answer = expect(
        await send("POST", `${clerk.frontendUrl}${path}`, origin ? { headers: { origin } } : {}),
        200,
      );
      return await makePage().exchange(answer.jwt);
    };
    expect(await ask(service.pageOrigin), 200);
    for (const origin of [
      `https://local-0123456789abcdef.${service.domain}`,
      service.relayUrl,
      "null",
      undefined, // Clerk's library refuses this one, a token that names no page
    ]) {
      expect(await ask(origin), 401);
    }
  });

  const appSignedIn = await step("the app signs in with an application of its own", async () => {
    const { app } = clerk;
    Assert.notEqual(app.clientId, clerk.clientId);
    for (const redirectUri of app.redirectUris) await signIn(app.clientId, redirectUri);
    const { tokens, unused } = await signIn(app.clientId, app.redirectUris[0]!);
    // Neither application can use what the other was given.
    expect(await token({ ...unused, client_id: clerk.clientId }), 400);
    const refresh = { grant_type: "refresh_token", refresh_token: tokens.refresh_token };
    expect(await token(refresh), 400);
    // It has no code for another device: whoever talks somebody into typing one would be let in.
    const device = await oauth("device_authorization", { client_id: app.clientId, scope });
    Assert.equal(expect(device, 400).error, "unauthorized_client");
    return expect(await token({ ...refresh, client_id: app.clientId }), 200);
  });
  const appToken = appSignedIn.access_token as string;

  await step("the app's sign-in opens the account, the command line's only looks", async () => {
    const wrong = expect(await makePage().exchange("not-a-token"), 401);
    const refused = async (subject: string) => {
      const { traceId: _, ...answer } = expect(await makePage().exchange(subject), 401);
      const { traceId: __, ...asEver } = wrong;
      Assert.deepEqual(answer, asEver);
    };
    const opaque = async (clientId: string) =>
      (await control("/oauth-token", { clientId, opaque: true })).token as string;
    for (const good of [appToken, await opaque(clerk.app.clientId)]) {
      expect(await list(good), 200);
      expect(await makePage().exchange(good), 200);
    }
    for (const only of [bearer, await opaque(clerk.clientId)]) {
      expect(await list(only), 200);
      await refused(only);
    }
  });
  await step("nothing else that Clerk or somebody else signs is taken", async () => {
    // Clerk's library itself takes the token of any application of its instance, and any issuer.
    const another = { clientId: "another-application" };
    const issuer = "https://clerk.somebody-else.test";
    const { clientId } = clerk.app;
    // All is right with it but the kind that stands in its header.
    const type = "JWT";
    for (const bad of [
      (await control("/oauth-token", { clientId, type })).token,
      (await control("/oauth-token", { type })).token,
      (await control("/oauth-token", another)).token,
      (await control("/oauth-token", { ...another, opaque: true })).token,
      (await control("/oauth-token", { clientId, issuer })).token,
      signedByAnother(appToken),
      appSignedIn.id_token,
      appSignedIn.refresh_token,
      signedIn.id_token,
    ]) {
      expect(await list(bad), 401);
      expect(await makePage().exchange(bad), 401);
    }
  });

  await step("a token that Clerk has ended is taken from neither application", async () => {
    // Clerk is asked about an opaque token, and its library passes on an ended one as a good one.
    for (const clientId of [clerk.app.clientId, clerk.clientId]) {
      for (const ended of ["revoked", "expired"]) {
        const { token: over } = await control("/oauth-token", { clientId, opaque: true, ended });
        expect(await list(over), 401);
        expect(await makePage().exchange(over), 401);
      }
    }
  });

  const machine = await makeMachine("Round machine");
  machines.push(machine);
  const linked = await step(
    "the machine is linked and gets its name and its tunnel token",
    async () => {
      const answer = expect(await machine.link(bearer), 200);
      Assert.equal(answer.environmentId, machine.id);
      Assert.match(
        answer.endpoint.httpBaseUrl,
        new RegExp(
          `^https://local-[0-9a-f]{16}\\.${service.domain.replaceAll(".", "\\.")}/?$`,
          "u",
        ),
      );
      Assert.ok(answer.endpointRuntime.connectorToken);
      const { tunnels, dnsRecords } = await control("/state");
      Assert.equal(tunnels.length, 1);
      Assert.equal(dnsRecords[0].content, `${tunnels[0].id}.cfargotunnel.com`);
      return answer;
    },
  );
  const hostname = new URL(linked.endpoint.httpBaseUrl).hostname;

  const page = makePage();
  const session = (await control("/session-token", {})).token as string;
  await step("the page lists the machine", async () => {
    const answer = expect(
      await relay("GET", "/v1/environments", { headers: { authorization: `Bearer ${session}` } }),
      200,
    );
    const list = Array.isArray(answer) ? answer : answer.environments;
    Assert.deepEqual(
      list.map((entry: { readonly environmentId: string }) => entry.environmentId),
      [machine.id],
    );
  });
  const access = await step(
    "the page's sign-in becomes a token that is bound to the page's key",
    async () => {
      const answer = expect(await page.exchange(session), 200);
      Assert.equal(answer.token_type, "DPoP");
      // Somebody else's key cannot use it.
      expect(
        await makePage().call(answer.access_token, `/v1/environments/${machine.id}/status`),
        401,
      );
      return answer.access_token as string;
    },
  );
  await step("the service asks the machine how it is, over the machine's public name", async () => {
    Assert.equal(
      expect(await page.call(access, `/v1/environments/${machine.id}/status`), 200).status,
      "online",
    );
    Assert.deepEqual(machine.asked.at(-1), {
      path: "/api/t3-connect/health",
      host: hostname,
      scheme: "https",
    });
  });
  await step("the page connects: the machine makes a one-time credential for it", async () => {
    const body = { clientProofKeyThumbprint: page.thumbprint };
    const answer = expect(
      await page.call(access, `/v1/environments/${machine.id}/connect`, body),
      200,
    );
    Assert.match(answer.credential, /^boot-/u);
    Assert.equal(new URL(answer.endpoint.httpBaseUrl).hostname, hostname);
    Assert.equal(machine.asked.at(-1)!.path, "/api/t3-connect/mint-credential");
  });
  await step("the app does all of it with its own sign-in", async () => {
    const listed = expect(await list(appToken), 200);
    Assert.deepEqual(
      (Array.isArray(listed) ? listed : listed.environments).map(
        (entry: { readonly environmentId: string }) => entry.environmentId,
      ),
      [machine.id],
    );
    const app = makePage();
    const opened = expect(await app.exchange(appToken), 200).access_token as string;
    const path = `/v1/environments/${machine.id}`;
    Assert.equal(expect(await app.call(opened, `${path}/status`), 200).status, "online");
    const connect = { clientProofKeyThumbprint: app.thumbprint };
    const answer = expect(await app.call(opened, `${path}/connect`, connect), 200);
    Assert.match(answer.credential, /^boot-/u);
    // The account's own token opens no machine by itself, only the one that is bound to a key.
    for (const itself of [appToken, bearer]) {
      expect(await app.call(itself, `${path}/connect`, connect), 401);
    }
  });
  await step("signing out in the app ends the renewing, and not the token of the day", async () => {
    const { tokens } = await signIn(clerk.app.clientId, clerk.app.redirectUris[1]!);
    const { clientId } = clerk.app;
    // Only its own application can end it.
    expect(await oauth("token/revoke", { token: tokens.refresh_token }), 200);
    const refresh = { client_id: clientId, grant_type: "refresh_token" };
    const renewed = expect(await token({ ...refresh, refresh_token: tokens.refresh_token }), 200);
    expect(await oauth("token/revoke", { client_id: clientId, token: renewed.refresh_token }), 200);
    expect(await oauth("token/revoke", { client_id: clientId, token: renewed.refresh_token }), 200);
    const again = await token({ ...refresh, refresh_token: renewed.refresh_token });
    Assert.equal(expect(again, 400).error, "invalid_grant");
    // It is signed, and the service does not ask Clerk about it.
    expect(await makePage().exchange(renewed.access_token), 200);
  });
  await step("the machine answers under its public name", async () => {
    Assert.deepEqual(await throughEdge(hostname, "/hello"), {
      status: 200,
      text: "machine Round machine says /hello",
    });
  });
  await step("another person sees nothing of it", async () => {
    const other = await control("/users", {});
    const { token: theirs } = await control("/session-token", { user: other.id });
    const answer = expect(
      await relay("GET", "/v1/environments", { headers: { authorization: `Bearer ${theirs}` } }),
      200,
    );
    Assert.equal((Array.isArray(answer) ? answer : answer.environments).length, 0);
    const stranger = makePage();
    const strange = expect(await stranger.exchange(theirs), 200).access_token;
    const refused = await stranger.call(strange, `/v1/environments/${machine.id}/connect`, {
      clientProofKeyThumbprint: stranger.thumbprint,
    });
    Assert.ok(refused.status === 403 || refused.status === 404, `got ${refused.status}`);
  });
  await step("a machine that does not answer is reported as such", async () => {
    const [{ id }] = (await control("/state")).tunnels;
    await control("/connector", { token: linked.endpointRuntime.connectorToken, connected: true });
    await control("/connector", { token: linked.endpointRuntime.connectorToken, connected: false });
    Assert.equal((await throughEdge(hostname, "/hello")).status, 530);
    const answer = await page.call(access, `/v1/environments/${machine.id}/status`);
    Assert.notEqual(answer.body.status, "online");
    await control("/connector", { token: linked.endpointRuntime.connectorToken, connected: true });
    Assert.equal(
      (await control("/state")).tunnels.find((tunnel: { readonly id: string }) => tunnel.id === id)
        .status,
      "healthy",
    );
    Assert.equal(
      expect(await page.call(access, `/v1/environments/${machine.id}/status`), 200).status,
      "online",
    );
  });

  const askForPush = (credential: string, body: unknown) =>
    relay("POST", `/v1/environments/${machine.id}/web-push-signature`, {
      headers: { authorization: `Bearer ${credential}` },
      body,
    });
  const apple = { audience: "https://web.push.apple.com" };
  await step("the machine gets a signature for a push service, and nobody else does", async () => {
    const answer = expect(await askForPush(linked.environmentCredential, apple), 200);
    const { claims } = openPushToken(answer);
    Assert.equal(claims.aud, apple.audience);
    Assert.equal(claims.sub, service.pageOrigin);
    Assert.ok(claims.exp > seconds() + 10 * 3_600 && claims.exp <= seconds() + 12 * 3_600);
    Assert.deepEqual(expect(await askForPush(linked.environmentCredential, {}), 200), {
      publicKey: answer.publicKey,
    });
    for (const stranger of [bearer, session, access, "t3env_made_up"]) {
      expect(await askForPush(stranger, apple), 401);
    }
    const elsewhere = { audience: "https://example.test" };
    expect(await askForPush(linked.environmentCredential, elsewhere), 400);
    let last = await askForPush(linked.environmentCredential, apple);
    // The limit is 10 a minute, and a new minute may begin in between.
    for (let more = 0; more < 22 && last.status === 200; more++) {
      last = await askForPush(linked.environmentCredential, apple);
    }
    Assert.equal(expect(last, 429).retryAfterSeconds, 60);
  });

  await step("one account links five machines and not a sixth", async () => {
    for (const label of ["Second", "Third", "Fourth", "Fifth"]) {
      const next = await makeMachine(label);
      machines.push(next);
      expect(await next.link(bearer), 200);
    }
    const sixth = await makeMachine("Sixth");
    machines.push(sixth);
    Assert.equal(expect(await sixth.link(bearer), 403).maxTunnels, 5);
    // What a page and an app show as "5 of 5", whatever they were built with.
    for (const signIn of [session, appToken]) {
      const headers = { authorization: `Bearer ${signIn}` };
      const told = expect(await relay("GET", "/v1/client/t3chat-link", { headers }), 200);
      Assert.deepEqual(told, { available: false, link: null, maxTunnelsOverride: 5 });
    }
  });

  await step("a full service takes no new machine, and keeps the ones it has", async () => {
    await control("/switches", { maximumTunnels: 5 });
    const other = await control("/users", {});
    const { token: theirs } = await control("/session-token", { user: other.id });
    const late = await makeMachine("Too late");
    machines.push(late);
    const refused = expect(await late.link(theirs), 503);
    Assert.equal(refused.code, "environment_link_unavailable");
    Assert.match(refused.provisioningStage, /is full, all 5 places are taken/u);
    expect(await machine.link(bearer), 200);
    await control("/switches", { maximumTunnels: 6 });
    expect(await late.link(theirs), 200);
    await control("/switches", { maximumTunnels: 900 });
  });

  await step("the app of a lost computer is signed out from the page", async () => {
    const path = "/v1/client/app-sign-ins";
    const headers = { authorization: `Bearer ${session}` };
    // As the app and the page do it together: the page's code comes back beside the app's own part.
    const signInWithCode = async (app: ReturnType<typeof makePage>, name: string) => {
      const asked = { headers, body: { key: app.thumbprint } };
      const { code } = expect(await relay("POST", path, asked), 200);
      const state = `${Crypto.randomUUID()}.${code}`;
      const { tokens } = await signIn(clerk.app.clientId, clerk.app.redirectUris[0]!, state);
      const more = { app_code: code, app_name: name, app_system: "Linux" };
      return {
        token: tokens.access_token as string,
        access: expect(await app.exchange(tokens.access_token, more), 200).access_token as string,
      };
    };
    const [lost, desk] = [makePage(), makePage()];
    const [atLost, atDesk] = [
      await signInWithCode(lost, "Lost laptop"),
      await signInWithCode(desk, "Desk"),
    ];
    const status = `/v1/environments/${machine.id}/status`;
    expect(await lost.call(atLost.access, status), 200);
    const { apps } = expect(await relay("GET", path, { headers }), 200);
    const { name } = apps.find((app: { readonly key: string }) => app.key === lost.thumbprint);
    Assert.equal(name, "Lost laptop");

    const own = { headers: { authorization: `Bearer ${atLost.token}` } };
    expect(await relay("DELETE", `${path}/${desk.thumbprint}`, own), 401);
    expect(await relay("DELETE", `${path}/${lost.thumbprint}`, { headers }), 200);

    const refused = (answer: Answer, why: string) =>
      Assert.equal(expect(answer, 401).appSignIn, why);
    refused(await lost.call(atLost.access, status), "ended");
    refused(await lost.exchange(atLost.token), "ended");
    refused(await lost.ask("GET", "/v1/environments", atLost.token), "ended");
    refused(await makePage().exchange(atLost.token), "unconfirmed");
    refused(await list(atLost.token), "unconfirmed");
    expect(await desk.call(atDesk.access, status), 200);
    expect(await desk.exchange(atDesk.token), 200);
    expect(await desk.ask("GET", "/v1/environments", atDesk.token), 200);
    for (const other of [session, bearer]) expect(await list(other), 200);
    expect(await page.call(access, status), 200);
  });

  await step("a closed service refuses sign-ins, links and connections, and says why", async () => {
    await control("/switches", { closed: true });
    const refusals = [
      await page.exchange(session),
      await page.exchange(appToken),
      await machine.link(bearer),
      await page.call(access, `/v1/environments/${machine.id}/status`),
      await page.call(access, `/v1/environments/${machine.id}/connect`, {
        clientProofKeyThumbprint: page.thumbprint,
      }),
      await relay("POST", "/v1/host-requests", { body: "{}" }),
      await askForPush(linked.environmentCredential, apple),
      await relay("POST", "/v1/something-new", { body: "{}" }),
      await relay("GET", "/v1/hooks/0123456789abcdef/hook/token"),
    ];
    for (const refusal of refusals) {
      Assert.match(expect(refusal, 503).message, /^Talia Connect is closed\./u);
    }
    // What T3's page prints, word for word, when a link is refused.
    Assert.match(refusals[2]!.body.provisioningStage, /^Talia Connect is closed\./u);
    expect(
      await relay("GET", "/v1/environments", { headers: { authorization: `Bearer ${session}` } }),
      200,
    );
    expect(await relay("GET", "/health"), 200);
  });

  // Still closed: people must always get out.
  await step("the machine is unlinked: tunnel, name and access are gone", async () => {
    // From another place, while the machine is connected: Cloudflare would keep its tunnel, so the
    // service ends the connection first, and the machine cannot come back with the token it has.
    const { connectorToken } = linked.endpointRuntime;
    Assert.equal(
      (await control("/connector", { token: connectorToken, connected: true })).status,
      "healthy",
    );
    expect(
      await relay("DELETE", `/v1/client/environment-links/${machine.id}`, {
        headers: { authorization: `Bearer ${bearer}` },
      }),
      200,
    );
    const again = { body: { token: connectorToken, connected: true } };
    expect(await send("POST", `${service.controlUrl}/connector`, again), 401);
    const state = await control("/state");
    Assert.equal(
      state.tunnels.filter(
        (tunnel: { readonly deletedAt: string | null }) => tunnel.deletedAt === null,
      ).length,
      5, // four of this account, and somebody else's
    );
    Assert.ok(
      !state.dnsRecords.some((record: { readonly name: string }) => record.name === hostname),
    );
    Assert.equal((await throughEdge(hostname, "/hello")).status, 530);
    await control("/switches", { closed: false });
    const answer = await page.call(access, `/v1/environments/${machine.id}/connect`, {
      clientProofKeyThumbprint: page.thumbprint,
    });
    Assert.equal(answer.status, 403);
  });
  await step("a deleted account loses its machines", async () => {
    Assert.ok((await control("/delete-user", {})).status < 300);
    await control("/timers", {});
    const { tunnels } = await control("/state");
    Assert.equal(
      tunnels.filter((tunnel: { readonly deletedAt: string | null }) => tunnel.deletedAt === null)
        .length,
      1, // somebody else's
    );
  });
  console.log(`1..${count}`);
};

await main().finally(() => Promise.all(machines.map((machine) => machine.close())));

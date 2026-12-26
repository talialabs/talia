// A stand-in for Clerk, for tests on this machine only. It signs people in without asking anything.
//
// Two sides, as with Clerk itself:
//   `frontend`  what a machine, the app and the page call: OAuth (code with PKCE, device code, refresh,
//               revoke), userinfo, the public keys, and session tokens made from a JWT template.
//   `backend`   what the account service calls at https://api.clerk.com through Clerk's own library.
// The shapes are the ones that Clerk's library (@clerk/backend) and T3's CliTokenManager.ts read.
import * as Crypto from "node:crypto";

import { json } from "./http.ts";

const minutes = (count: number) => count * 60_000;
const DEVICE_GRANT = "urn:ietf:params:oauth:grant-type:device_code";
/** In the header of every token that Clerk makes from a template; its library refuses one without it. */
const JWT_TEMPLATE_CATEGORY = "cl_B7d4PD222AAA";
const SCOPES = ["openid", "profile", "email", "offline_access"];

export interface ClerkUser {
  readonly id: string;
  readonly email: string;
  readonly name: string;
}
/** One OAuth application. All are public clients: PKCE, and no secret. */
export interface ClerkClient {
  readonly id: string;
  readonly redirectUris: ReadonlyArray<string>;
  /** "Device authorization grant" at Clerk: the code that is typed on another device. */
  readonly deviceGrant: boolean;
}
export interface ClerkOptions {
  readonly frontendUrl: () => string;
  readonly secretKey: string;
  readonly cli: ClerkClient;
  readonly app: ClerkClient;
  readonly jwtTemplate: string;
  readonly jwtAudience: string;
  readonly accessTokenSeconds: number;
  readonly deviceIntervalSeconds: number;
}
interface Grant {
  readonly clientId: string;
  readonly user: ClerkUser;
  readonly scopes: ReadonlyArray<string>;
}
interface Code extends Grant {
  readonly redirectUri: string;
  readonly challenge: string;
  readonly expiresAt: number;
}
interface AccessToken extends Grant {
  readonly id: string;
  readonly expiresAt: number;
  /** Clerk still answers for a token that it ended, and says so. */
  readonly ended?: "revoked" | "expired" | undefined;
}
interface Device {
  readonly clientId: string;
  readonly userCode: string;
  readonly scopes: ReadonlyArray<string>;
  readonly expiresAt: number;
  lastPollAt: number;
  intervalMs: number;
  decision: { readonly approved: boolean; readonly user: ClerkUser } | undefined;
}

const random = (bytes = 24) => Crypto.randomBytes(bytes).toString("base64url");
const base64Json = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
const page = (title: string, body: string, status = 200) =>
  new Response(
    `<!doctype html><meta charset="utf-8"><title>${title}</title><body style="font:16px system-ui;margin:4em">${body}</body>`,
    {
      status,
      headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" },
    },
  );
const escapeHtml = (text: string) =>
  text.replace(/[&<>"']/gu, (character) => `&#${character.charCodeAt(0)};`);
const oauthError = (error: string, description: string, status = 400) =>
  json({ error, error_description: description }, status);

export const makeClerk = (options: ClerkOptions) => {
  const { privateKey, publicKey } = Crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
  const keyId = `ins_${random(12)}`;
  const publicJwk = {
    ...publicKey.export({ format: "jwk" }),
    kid: keyId,
    use: "sig",
    alg: "RS256",
  };

  const clients = new Map([options.cli, options.app].map((client) => [client.id, client]));
  const users = new Map<string, ClerkUser>();
  const codes = new Map<string, Code>();
  const accessTokens = new Map<string, AccessToken>();
  const refreshTokens = new Map<string, Grant>();
  const devices = new Map<string, Device>();

  const addUser = (
    input: {
      readonly id?: string | undefined;
      readonly email?: string | undefined;
      readonly name?: string | undefined;
    } = {},
  ) => {
    const id = input.id ?? `user_local${users.size + 1}`;
    const user = {
      id,
      email: input.email ?? `${id}@example.test`,
      name: input.name ?? `Local Person ${users.size + 1}`,
    };
    users.set(id, user);
    return user;
  };
  const signedIn = addUser();
  /** The person who is signed in at the stand-in's browser pages, unless the request names another. */
  const person = (id: string | null | undefined) =>
    id ? users.get(id) : (users.get(signedIn.id) ?? [...users.values()][0]);

  const signJwt = (
    claims: Record<string, unknown>,
    seconds: number,
    header: Record<string, string> = {},
  ) => {
    const now = Math.floor(Date.now() / 1_000);
    const input = `${base64Json({ alg: "RS256", kid: keyId, typ: "JWT", ...header })}.${base64Json({
      iss: options.frontendUrl(),
      iat: now,
      nbf: now - 5,
      exp: now + seconds,
      jti: random(12),
      ...claims,
    })}`;
    return `${input}.${Crypto.sign("sha256", Buffer.from(input), privateKey).toString("base64url")}`;
  };

  /** What `getToken({ template })` gives a signed-in page. Clerk's templates last 60 seconds by default. */
  const sessionToken = (
    user: ClerkUser,
    token: {
      readonly audience?: string | undefined;
      readonly seconds?: number | undefined;
      /** The page that asks for the token. */
      readonly origin?: string | undefined;
    } = {},
  ) =>
    signJwt(
      {
        sub: user.id,
        sid: `sess_${user.id}`,
        sts: "active",
        aud: token.audience ?? options.jwtAudience,
        ...(token.origin === undefined ? {} : { azp: token.origin }),
      },
      token.seconds ?? 60,
      { cat: JWT_TEMPLATE_CATEGORY },
    );

  /**
   * An access token as Clerk makes them: signed, so that nobody has to ask Clerk about it. `opaque`
   * is the other kind, which an instance can be switched to, and which can be `ended`. With `issuer`
   * or `type` (of the header) it is one that Clerk never makes.
   */
  const oauthToken = (
    { clientId, user, scopes }: Grant,
    other: {
      readonly opaque?: boolean;
      readonly ended?: AccessToken["ended"];
      readonly issuer?: string | undefined;
      readonly type?: string | undefined;
    } = {},
  ) => {
    const id = `oat_id_${random(8)}`;
    const accessToken = other.opaque
      ? `oat_${random()}`
      : signJwt(
          {
            // Clerk's own address, always with https, as the service reads it from the publishable key.
            iss: other.issuer ?? `https://${new URL(options.frontendUrl()).host}`,
            jti: id,
            sub: user.id,
            client_id: clientId,
            scope: scopes.join(" "),
          },
          options.accessTokenSeconds,
          { typ: other.type ?? "at+jwt" },
        );
    const expiresAt = Date.now() + options.accessTokenSeconds * 1_000;
    accessTokens.set(accessToken, { id, clientId, user, scopes, expiresAt, ended: other.ended });
    return accessToken;
  };
  const issueTokens = ({ clientId, user, scopes }: Grant) => {
    const accessToken = oauthToken({ clientId, user, scopes });
    const refreshToken = scopes.includes("offline_access") ? `ort_${random()}` : undefined;
    if (refreshToken) refreshTokens.set(refreshToken, { clientId, user, scopes });
    return json({
      access_token: accessToken,
      token_type: "Bearer",
      expires_in: options.accessTokenSeconds,
      scope: scopes.join(" "),
      ...(refreshToken ? { refresh_token: refreshToken } : {}),
      ...(scopes.includes("openid")
        ? {
            id_token: signJwt(
              { sub: user.id, aud: clientId, ...claimsFor({ user, scopes }) },
              options.accessTokenSeconds,
            ),
          }
        : {}),
    });
  };
  const claimsFor = ({ user, scopes }: Omit<Grant, "clientId">) => ({
    ...(scopes.includes("email") ? { email: user.email, email_verified: true } : {}),
    ...(scopes.includes("profile") ? { name: user.name, preferred_username: user.id } : {}),
  });
  const requestedScopes = (value: string | null) => {
    const scopes = (value ?? "").split(" ").filter((scope) => scope !== "");
    return scopes.every((scope) => SCOPES.includes(scope)) ? scopes : undefined;
  };

  const authorize = (query: URLSearchParams) => {
    const redirectUri = query.get("redirect_uri") ?? "";
    // Never send anybody to an address that was not registered: say it on the page instead.
    const client = clients.get(query.get("client_id") ?? "");
    if (!client) return oauthError("invalid_client", "Unknown client_id.", 401);
    if (!client.redirectUris.includes(redirectUri)) {
      return oauthError("invalid_request", "This redirect_uri is not registered.");
    }
    const back = (params: Record<string, string>) => {
      const target = new URL(redirectUri);
      for (const [name, value] of Object.entries(params)) target.searchParams.set(name, value);
      const state = query.get("state");
      if (state !== null) target.searchParams.set("state", state);
      return new Response(null, { status: 302, headers: { location: target.href } });
    };
    const fail = (error: string, description: string) =>
      back({ error, error_description: description });
    if (query.get("response_type") !== "code")
      return fail("unsupported_response_type", "Only code is offered.");
    const challenge = query.get("code_challenge") ?? "";
    if (query.get("code_challenge_method") !== "S256" || challenge === "") {
      return fail("invalid_request", "A public client has to send an S256 code_challenge.");
    }
    const scopes = requestedScopes(query.get("scope"));
    if (!scopes) return fail("invalid_scope", "Unknown scope.");
    const user = person(query.get("as"));
    if (!user || query.has("deny")) return fail("access_denied", "The person said no.");
    const code = random();
    codes.set(code, {
      ...{ clientId: client.id, user, scopes, redirectUri, challenge },
      expiresAt: Date.now() + minutes(10),
    });
    return back({ code });
  };

  const token = (form: URLSearchParams) => {
    const client = clients.get(form.get("client_id") ?? "");
    if (!client) return oauthError("invalid_client", "Unknown client_id.", 401);
    switch (form.get("grant_type")) {
      case "authorization_code": {
        const key = form.get("code") ?? "";
        const code = codes.get(key);
        codes.delete(key);
        const verifier = form.get("code_verifier") ?? "";
        if (
          !code ||
          code.clientId !== client.id ||
          code.expiresAt < Date.now() ||
          code.redirectUri !== form.get("redirect_uri") ||
          Crypto.createHash("sha256").update(verifier).digest("base64url") !== code.challenge
        ) {
          return oauthError("invalid_grant", "The code is unknown, used, too old or not yours.");
        }
        return issueTokens(code);
      }
      case "refresh_token": {
        const key = form.get("refresh_token") ?? "";
        const grant = refreshTokens.get(key);
        if (grant?.clientId !== client.id)
          return oauthError("invalid_grant", "The refresh token is unknown, used or not yours.");
        refreshTokens.delete(key);
        return issueTokens(grant);
      }
      case DEVICE_GRANT: {
        if (!client.deviceGrant)
          return oauthError("unauthorized_client", "This application has no device grant.");
        const key = form.get("device_code") ?? "";
        const device = devices.get(key);
        if (device?.clientId !== client.id)
          return oauthError("invalid_grant", "Unknown device_code.");
        const now = Date.now();
        if (device.expiresAt < now)
          return oauthError("expired_token", "The device code is too old.");
        if (!device.decision) {
          const early = now - device.lastPollAt < device.intervalMs - 100;
          device.lastPollAt = now;
          if (!early) return oauthError("authorization_pending", "Nobody has decided yet.");
          device.intervalMs += 5_000;
          return oauthError("slow_down", "Ask less often.");
        }
        devices.delete(key);
        return device.decision.approved
          ? issueTokens({ ...device, user: device.decision.user })
          : oauthError("access_denied", "The person said no.");
      }
      default:
        return oauthError("unsupported_grant_type", "Unknown grant_type.");
    }
  };

  const deviceAuthorization = (form: URLSearchParams) => {
    const client = clients.get(form.get("client_id") ?? "");
    if (!client) return oauthError("invalid_client", "Unknown client_id.", 401);
    if (!client.deviceGrant)
      return oauthError("unauthorized_client", "This application has no device grant.");
    const scopes = requestedScopes(form.get("scope"));
    if (!scopes) return oauthError("invalid_scope", "Unknown scope.");
    const letters = Array.from(
      Crypto.randomBytes(8),
      (byte) => "BCDFGHJKLMNPQRSTVWXZ"[byte % 20],
    ).join("");
    const userCode = `${letters.slice(0, 4)}-${letters.slice(4)}`;
    const deviceCode = random();
    const intervalMs = options.deviceIntervalSeconds * 1_000;
    devices.set(deviceCode, {
      clientId: client.id,
      userCode,
      scopes,
      expiresAt: Date.now() + minutes(15),
      lastPollAt: 0,
      intervalMs,
      decision: undefined,
    });
    const verification = `${options.frontendUrl()}/oauth/device`;
    return json({
      device_code: deviceCode,
      user_code: userCode,
      verification_uri: verification,
      verification_uri_complete: `${verification}?user_code=${userCode}`,
      expires_in: 900,
      interval: options.deviceIntervalSeconds,
    });
  };
  const decideDevice = (input: {
    readonly userCode: string;
    readonly approve: boolean;
    readonly user?: string | null | undefined;
  }) => {
    const wanted = input.userCode.trim().toUpperCase();
    const device = [...devices.values()].find(
      (entry) => entry.userCode === wanted && !entry.decision,
    );
    const user = person(input.user);
    if (!device || !user || device.expiresAt < Date.now()) return false;
    device.decision = { approved: input.approve, user };
    return true;
  };

  /**
   * What signing out in the app asks for (RFC 7009): the token is good no more, and an unknown one is
   * no error. A signed access token stays good at the account service, which does not ask Clerk.
   */
  const revoke = (form: URLSearchParams) => {
    const clientId = form.get("client_id") ?? "";
    if (!clients.has(clientId)) return oauthError("invalid_client", "Unknown client_id.", 401);
    const key = form.get("token") ?? "";
    for (const tokens of [refreshTokens, accessTokens])
      if (tokens.get(key)?.clientId === clientId) tokens.delete(key);
    return new Response(null, { status: 200 });
  };

  const bearer = (request: Request) =>
    /^Bearer +(.+)$/iu.exec(request.headers.get("authorization") ?? "")?.[1] ?? "";
  const metadata = () => {
    const issuer = options.frontendUrl();
    return json({
      issuer,
      authorization_endpoint: `${issuer}/oauth/authorize`,
      token_endpoint: `${issuer}/oauth/token`,
      revocation_endpoint: `${issuer}/oauth/token/revoke`,
      device_authorization_endpoint: `${issuer}/oauth/device_authorization`,
      userinfo_endpoint: `${issuer}/oauth/userinfo`,
      jwks_uri: `${issuer}/.well-known/jwks.json`,
      response_types_supported: ["code"],
      grant_types_supported: ["authorization_code", "refresh_token", DEVICE_GRANT],
      code_challenge_methods_supported: ["S256"],
      token_endpoint_auth_methods_supported: ["none"],
      id_token_signing_alg_values_supported: ["RS256"],
      subject_types_supported: ["public"],
      scopes_supported: SCOPES,
    });
  };

  const frontend = async (request: Request): Promise<Response> => {
    const url = new URL(request.url);
    const form = async () => new URLSearchParams(await request.text());
    const session = /^\/v1\/client\/sessions\/sess_([^/]+)\/tokens\/([^/]+)$/u.exec(url.pathname);
    if (session && request.method === "POST") {
      const user = users.get(session[1]!);
      return user && session[2] === options.jwtTemplate
        ? json({
            object: "token",
            jwt: sessionToken(user, { origin: request.headers.get("origin") ?? undefined }),
          })
        : json({ errors: [{ code: "resource_not_found", message: "not found" }] }, 404);
    }
    switch (`${request.method} ${url.pathname}`) {
      case "GET /.well-known/openid-configuration":
      case "GET /.well-known/oauth-authorization-server":
        return metadata();
      case "GET /.well-known/jwks.json":
        return json({ keys: [publicJwk] });
      case "GET /oauth/authorize":
        return authorize(url.searchParams);
      case "POST /oauth/token":
        return token(await form());
      case "POST /oauth/token/revoke":
        return revoke(await form());
      case "POST /oauth/device_authorization":
        return deviceAuthorization(await form());
      case "GET /oauth/device":
        return page(
          "Sign in a device",
          `<form method="post"><p>Does this code stand on the device you want to sign in?</p>
          <input name="user_code" value="${escapeHtml(url.searchParams.get("user_code") ?? "")}">
          <button name="decision" value="approve">Yes</button> <button name="decision" value="deny">No</button></form>`,
        );
      case "POST /oauth/device": {
        const answer = await form();
        const approve = answer.get("decision") !== "deny";
        return decideDevice({
          userCode: answer.get("user_code") ?? "",
          approve,
          user: answer.get("as"),
        })
          ? page("Done", approve ? "The device is signed in." : "The device was refused.")
          : page("Unknown code", "This code is unknown, used or too old.", 404);
      }
      case "GET /oauth/userinfo":
      case "POST /oauth/userinfo": {
        const found = accessTokens.get(bearer(request));
        return found && !found.ended && found.expiresAt > Date.now()
          ? json({ sub: found.user.id, ...claimsFor(found) })
          : oauthError("invalid_token", "The access token is unknown or too old.", 401);
      }
      // What the hosted page does at /connect: it reads the request of the machine or of the app
      // (client=app) behind the # and goes on to the authorize address. With it, T3CODE_HOSTED_APP_URL
      // can point to this stand-in.
      case "GET /connect":
        return page(
          "Connect",
          `<script>
          const asked = new URLSearchParams(location.hash.slice(1));
          const target = new URL("/oauth/authorize", location.href);
          target.search = new URLSearchParams({
            client_id: asked.get("client") === "app" ? ${JSON.stringify(options.app.id)} : ${JSON.stringify(options.cli.id)},
            response_type: "code", scope: ${JSON.stringify(SCOPES.join(" "))},
            redirect_uri: "http://127.0.0.1:" + asked.get("port") + "/callback",
            state: asked.get("state"), code_challenge: asked.get("challenge"), code_challenge_method: "S256",
          });
          location.replace(target);
          </script>`,
        );
      default:
        return json({ errors: [{ code: "resource_not_found", message: "not found" }] }, 404);
    }
  };

  /** Answers for https://api.clerk.com. Only for the secret key that the account service was given. */
  const backend = async (request: Request): Promise<Response> => {
    const url = new URL(request.url);
    const missing = json({ errors: [{ code: "resource_not_found", message: "not found" }] }, 404);
    if (bearer(request) !== options.secretKey) {
      return json(
        {
          errors: [
            { code: "clerk_key_invalid", message: "The provided Clerk Secret Key is invalid." },
          ],
        },
        401,
      );
    }
    if (request.method === "GET" && url.pathname === "/v1/jwks") return json({ keys: [publicJwk] });
    if (request.method === "POST" && url.pathname === "/oauth_applications/access_tokens/verify") {
      const { access_token: value } = (await request.json()) as { readonly access_token?: string };
      const found = accessTokens.get(value ?? "");
      if (!found || found.expiresAt <= Date.now()) return missing;
      return json({
        object: "clerk_idp_oauth_access_token",
        id: found.id,
        client_id: found.clientId,
        type: "oauth_token",
        subject: found.user.id,
        scopes: found.scopes,
        revoked: found.ended === "revoked",
        revocation_reason: null,
        expired: found.ended === "expired",
        expiration: found.expiresAt,
        created_at: Date.now(),
        updated_at: Date.now(),
      });
    }
    const user = users.get(/^\/v1\/users\/([^/]+)$/u.exec(url.pathname)?.[1] ?? "");
    if (request.method !== "GET" || !user) return missing;
    const emailId = `idn_${user.id}`;
    return json({
      object: "user",
      id: user.id,
      first_name: user.name,
      primary_email_address_id: emailId,
      email_addresses: [
        {
          object: "email_address",
          id: emailId,
          email_address: user.email,
          verification: { object: "verification_otp", status: "verified", strategy: "email_code" },
          linked_to: [],
        },
      ],
    });
  };

  /** Ends every sign-in of a person, as "sign out of all devices" on Clerk's account page would. */
  const signOut = (user: ClerkUser) => {
    for (const [key, value] of accessTokens)
      if (value.user.id === user.id) accessTokens.delete(key);
    for (const [key, value] of refreshTokens)
      if (value.user.id === user.id) refreshTokens.delete(key);
    for (const [key, value] of codes) if (value.user.id === user.id) codes.delete(key);
  };

  return {
    ...{ users, person, addUser, signOut, frontend, backend },
    ...{ sessionToken, oauthToken, decideDevice },
  };
};
export type Clerk = ReturnType<typeof makeClerk>;

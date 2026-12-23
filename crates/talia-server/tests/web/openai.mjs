// A stand-in for OpenAI's sign-in on this machine: the configuration it is
// found by, its page, which sends the browser straight back, its token answers
// and the models of the account. `TALIA_CHATGPT_SIGN_IN` takes its `base`.
import { generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { createServer } from "node:http";

/** Serves until `close`. Whoever signs in is `email`. */
export async function openAi({ email, model }) {
  const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const key = { ...publicKey.export({ format: "jwk" }), kid: "walk", alg: "RS256", use: "sig" };
  const encoded = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const signed = (claims) => {
    const text = `${encoded({ alg: "RS256", kid: "walk" })}.${encoded(claims)}`;
    return `${text}.${sign("sha256", Buffer.from(text), privateKey).toString("base64url")}`;
  };
  /** The `nonce` of each code that was given out. */
  const nonces = new Map();
  let base;
  const server = createServer(async (request, response) => {
    const url = new URL(request.url, base);
    const answer = (body) => {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify(body));
    };
    switch (url.pathname) {
      case "/.well-known/openid-configuration":
        return answer({
          issuer: base,
          authorization_endpoint: `${base}authorize`,
          token_endpoint: `${base}token`,
          jwks_uri: `${base}keys`,
        });
      case "/keys":
        return answer({ keys: [key] });
      case "/authorize": {
        const code = randomBytes(12).toString("hex");
        nonces.set(code, url.searchParams.get("nonce"));
        const back = new URL(url.searchParams.get("redirect_uri"));
        const state = url.searchParams.get("state");
        back.search = new URLSearchParams({ code, state, client_id: "oaiapp_walk" }).toString();
        response.writeHead(302, { location: back.href });
        return response.end();
      }
      case "/token": {
        let body = "";
        for await (const chunk of request) body += chunk;
        const form = new URLSearchParams(body);
        const now = Math.floor(Date.now() / 1000);
        const claims = { iss: base, aud: form.get("client_id"), sub: "user-walk", email, iat: now, exp: now + 3600 };
        return answer({
          access_token: "walk-access",
          refresh_token: "walk-refresh",
          token_type: "Bearer",
          expires_in: 86_400,
          scope: "openid email profile offline_access chatgpt.tokens.use.direct",
          id_token: signed({ ...claims, nonce: nonces.get(form.get("code")) }),
        });
      }
      case "/v1/models":
        return answer({ models: [{ ...model, visibility: "list" }] });
      default:
        response.writeHead(404);
        return response.end();
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${server.address().port}/`;
  return {
    base,
    close: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}

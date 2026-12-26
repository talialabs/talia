// A key for phone notices (CONNECT_PUSH_KEY) that is made up at each run, in the form README.md, "The
// key for phone notices", makes the real one in. None is written down anywhere, here least of all.
import * as Crypto from "node:crypto";

export const makePushKey = (curve = "P-256"): string =>
  Crypto.generateKeyPairSync("ec", { namedCurve: curve })
    .privateKey.export({ format: "der", type: "pkcs8" })
    .toString("base64");

export interface PushToken {
  readonly header: unknown;
  readonly claims: { readonly aud: string; readonly exp: number; readonly sub: string };
}

/**
 * What a push service does with `Authorization: vapid t=<signature>, k=<publicKey>` (RFC 8292), with
 * Node's own cryptography and not with the service's. Throws when the signature is not of this key.
 */
export const openPushToken = (answer: {
  readonly publicKey: string;
  readonly signature: string;
}): PushToken => {
  const point = Buffer.from(answer.publicKey, "base64url");
  if (point.length !== 65 || point[0] !== 4) throw new Error("this is no uncompressed P-256 point");
  const key = Crypto.createPublicKey({
    format: "jwk",
    key: {
      kty: "EC",
      crv: "P-256",
      x: point.subarray(1, 33).toString("base64url"),
      y: point.subarray(33).toString("base64url"),
    },
  });
  const [header = "", claims = "", signature = "", ...more] = answer.signature.split(".");
  const good =
    more.length === 0 &&
    Crypto.verify(
      "sha256",
      Buffer.from(`${header}.${claims}`),
      { key, dsaEncoding: "ieee-p1363" },
      Buffer.from(signature, "base64url"),
    );
  if (!good) throw new Error("the signature is not of this key");
  const read = (part: string) => JSON.parse(Buffer.from(part, "base64url").toString()) as never;
  return { header: read(header), claims: read(claims) };
};

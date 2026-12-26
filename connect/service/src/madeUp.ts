// Made-up settings for a deployment that is not one: nobody's account, nobody's keys.
import * as FS from "node:fs";
import * as OS from "node:os";
import * as Path from "node:path";

import { makePushKey } from "./pushKey.ts";

export const ACCOUNT = "0".repeat(32);

/** Replaces the whole environment, the home as well: nothing on this machine may be read by mistake. */
export const useMadeUpSettings = (changed: Record<string, string> = {}): void => {
  const { PATH } = process.env;
  const home = FS.mkdtempSync(Path.join(OS.tmpdir(), "connect-made-up-"));
  process.on("exit", () => FS.rmSync(home, { recursive: true, force: true }));
  for (const name of Object.keys(process.env)) delete process.env[name];
  Object.assign(process.env, {
    PATH,
    HOME: home,
    CI: "1",
    ALCHEMY_TELEMETRY_DISABLED: "1",
    DO_NOT_TRACK: "1",
    RELAY_API_ZONE_NAME: "example.test",
    RELAY_TUNNEL_ZONE_NAME: "example.test",
    RELAY_MAX_TUNNELS: "900",
    CONNECT_CLOSED: "false",
    CONNECT_PAGE_ORIGIN: "https://app.example.test",
    RELAY_TUNNEL_CLEANUP_MODE: "enabled",
    RELAY_LEGACY_TUNNEL_CLEANUP_MODE: "enabled",
    APNS_ENABLED: "false",
    CLOUDFLARE_ACCOUNT_ID: ACCOUNT,
    CLOUDFLARE_API_TOKEN: "made-up-for-the-deployment",
    RELAY_CLOUDFLARE_API_TOKEN: "made-up-for-the-service",
    DATABASE_URL: "postgresql://made-up.user:made-up-p%40ss@database.example.test:5432/postgres",
    ALCHEMY_STATE_PASSPHRASE: "made-up-and-longer-than-24",
    CLERK_SECRET_KEY: "made-up-secret-key",
    CLERK_PUBLISHABLE_KEY: "made-up",
    CLERK_JWT_AUDIENCE: "made-up",
    CLERK_CLI_OAUTH_CLIENT_ID: "made-up",
    CLERK_APP_OAUTH_CLIENT_ID: "made-up-app",
    CLERK_WEBHOOK_SIGNING_SECRET: "made-up-signing-secret",
    CONNECT_PUSH_KEY: makePushKey(),
    ...changed,
  });
};

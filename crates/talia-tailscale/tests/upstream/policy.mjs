// Records what upstream makes of managed policies, as its desktop app asks before
// Tailscale Serve (`DesktopServerExposure.ts`, `remoteAllowed`), into policy.json.
// `record.sh` runs it; `cargo test` needs no Node.
import * as NodeFs from "node:fs";
import * as NodePath from "node:path";
import { createRequire } from "node:module";

const upstream = process.env.TALIA_UPSTREAM;
const load = createRequire(NodePath.join(upstream, "apps/server/package.json"));
const Effect = await import(load.resolve("effect/Effect"));
const NodeServices = await import(load.resolve("@effect/platform-node/NodeServices"));
const { readManagedPolicyFile } = await import(
  NodePath.join(upstream, "packages/shared/src/managedPolicyFile.ts")
);
const { managedPolicyDeniedMessage } = await import(
  NodePath.join(upstream, "packages/contracts/src/managedPolicy.ts")
);

const policy = (more = {}) => ({ schemaVersion: 1, organization: "Example Corp", ...more });
const limits = (some) => policy({ limits: some });
const provider = (instance) => limits({ providers: { instances: { codex: instance } } });
const documents = [
  policy(),
  policy({ organization: "  Example Corp  " }),
  policy({ organization: "  " }),
  policy({ organization: null }),
  policy({ schemaVersion: 2 }),
  policy({ schemaVersion: "1" }),
  policy({ supportUrl: "https://help.example.com" }),
  policy({ supportUrl: "" }),
  policy({ supportUrl: null }),
  policy({ more: 1 }),
  { organization: "Example Corp" },
  policy({ limits: null }),
  policy({ limits: [] }),
  limits({}),
  limits({ clients: ["remote"] }),
  limits({ clients: ["desktop", "local-browser", "remote"] }),
  limits({ clients: ["desktop"] }),
  limits({ clients: ["desktop", "local-browser"] }),
  policy({ organization: "  Example Corp ", limits: { clients: ["local-browser"] } }),
  limits({ clients: [] }),
  limits({ clients: ["phone"] }),
  limits({ clients: null }),
  limits({ clients: "desktop" }),
  limits({ connect: false }),
  limits({ connect: "no" }),
  limits({ tailscale: false }),
  limits({ maxRuntimeMode: "auto-accept-edits", clients: ["remote"] }),
  limits({ maxRuntimeMode: "all" }),
  limits({ webhookTasks: false, telemetry: false, browserCookieImport: false }),
  limits({ previewTunnel: false, worktreeLayoutCommands: true, linkedEnvironments: false }),
  limits({ providers: {} }),
  limits({ providers: { allowedDrivers: ["codex", " claudeAgent "] } }),
  limits({ providers: { allowedDrivers: [] } }),
  limits({ providers: { allowedDrivers: ["4codex"] } }),
  limits({ providers: { allowedDrivers: ["a".repeat(65)] } }),
  provider({ locked: true }),
  provider({ locked: true, environment: [{ name: "A_1", value: "" }], binaryPath: "/x", launchArgs: "-a" }),
  provider({}),
  provider({ locked: true, environment: [{ name: "1A", value: "" }] }),
  provider({ locked: true, environment: [{ name: "A" }] }),
  provider({ locked: true, environment: [{ name: "A", value: "", more: 1 }] }),
  provider({ locked: true, launchArgs: "  " }),
  limits({ providers: { instances: { "a b": { locked: true } } } }),
  limits({ updates: { mode: "off", allowNightly: false, feedUrl: "HTTPS://updates.example.com/x" } }),
  limits({ updates: { mode: "on" } }),
  limits({ updates: {} }),
  limits({ updates: { mode: "auto", feedUrl: "http://updates.example.com" } }),
  limits({ updates: { mode: "auto", feedUrl: "https:///x" } }),
  policy({ settings: { a: { value: null, locked: true } } }),
  policy({ settings: { a: { locked: true } } }),
  policy({ settings: { a: { value: 1 } } }),
  policy({ settings: { a: { value: 1, locked: true, more: 1 } } }),
  [],
  null,
].map((document) => JSON.stringify(document));
documents.push("", "{", '{"schemaVersion":1.0,"organization":"Example Corp"}');

const file = NodePath.join(process.env.HOME, "policy.json");
const rows = [];
for (const text of documents) {
  NodeFs.writeFileSync(file, text);
  const read = readManagedPolicyFile(file).pipe(
    Effect.match({
      onFailure: () => ({ usable: false }),
      onSuccess: (document) => ({
        usable: true,
        denied:
          (document.limits?.clients?.includes("remote") ?? true)
            ? null
            : managedPolicyDeniedMessage(document.organization, "connecting from other devices"),
      }),
    }),
    Effect.provide(NodeServices.layer),
  );
  rows.push({ text, ...(await Effect.runPromise(read)) });
}
NodeFs.writeFileSync(
  NodePath.join(import.meta.dirname, "policy.json"),
  `[\n${rows.map((row) => JSON.stringify(row)).join(",\n")}\n]\n`,
);

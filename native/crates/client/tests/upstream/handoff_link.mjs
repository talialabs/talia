// Writes expected/handoff_link.json: which machines the web app's hand-off card offers to link,
// at which addresses, and what it says when linking fails.
// Needs `. scripts/upstream-env.sh`, then `node handoff_link.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const show = (path) => git("show", `${WEB}:${path}`).toString("utf8");
const linkRequest = show("packages/client-runtime/src/linkRequest.ts");
const handoffRequest = show("packages/client-runtime/src/handoffRequest.ts");

/** From the line that starts with `from` to the first line that is `}` or `};` after it. */
const block = (source, from) => {
  const start = source.indexOf(from);
  if (start < 0) throw new Error(`${from} is gone`);
  const end = /^(\}|\};|\]\);)$/mu.exec(source.slice(start));
  return source.slice(start, start + end.index + end[0].length);
};

const route = (url) => ({ target: { _tag: "BearerConnectionTarget" }, url });
const environment = (id, { phase = "connected", reported = [], routes = [] } = {}) => ({
  environmentId: id,
  serverConfig: { directEndpoints: reported.map((httpBaseUrl) => ({ httpBaseUrl })) },
  entry: { target: { label: id.toUpperCase() }, enabled: true, routes: routes.map(route) },
  connection: { phase },
});

const ENVIRONMENTS = [
  environment("here", { routes: ["https://here.example.test"] }),
  environment("far", {
    reported: ["http://127.0.0.1:4773", "http://192.0.2.7:4773", "https://far.example.test"],
    routes: ["https://far.example.test", "http://localhost:4773", "http://10.0.0.9:4773"],
  }),
  environment("loop", {
    reported: ["http://[::1]:4773"],
    routes: ["http://127.1.2.3:1", "http://LOCALHOST:2"],
  }),
  environment("away", { phase: "offline", routes: ["https://away.example.test"] }),
  environment("linked", { routes: ["https://linked.example.test"] }),
  environment("lapsed", { routes: ["https://lapsed.example.test"] }),
  environment("odd", { routes: ["http://0.0.0.0:4773", "http://tower.localhost:4773"] }),
];
const LINKS = [
  { environmentId: "linked", status: "reachable" },
  { environmentId: "lapsed", status: "expired" },
];
const FAILURES = [
  { _tag: "PeerPairingCodeError", message: "No code." },
  { _tag: "EnvironmentAuthorizationError", message: "This session may not." },
  { _tag: "EnvironmentAuthorizationError", message: "  " },
  { _tag: "PeerLinkRequestError", message: "Already answered." },
  { _tag: "PeerLinkError", message: "It said no." },
  { _tag: "SchemaError", message: "bad request: SECRET" },
];

const dir = mkdtempSync(join(tmpdir(), "handoff-link-"));
try {
  writeFileSync(join(dir, "hosts.ts"), show("packages/shared/src/hostClassification.ts"));
  const code = [
    'import { isLocalLoopbackHost } from "./hosts.ts";',
    "const msg = (words) => words;",
    "const mSource = (words) => words;",
    "const errorDisplayMessage = () => undefined;",
    "const connectionRoutes = (entry) => entry.routes;",
    "const routeHttpBaseUrl = (route) => route.url;",
    'const resolveEnvironmentMachineKind = () => "server";',
    block(linkRequest, "const parsedUrl ="),
    block(linkRequest, "const isLoopbackUrl ="),
    block(linkRequest, "export function linkableMachines"),
    block(linkRequest, "const USER_FACING_FAILURE_TAGS"),
    block(linkRequest, "export function linkRequestFailureMessage"),
    // One expression, without braces.
    /^export const handoffLinkCandidates[\s\S]*?;$/mu.exec(handoffRequest)[0],
  ].join("\n");
  writeFileSync(join(dir, "link.ts"), code);
  const { linkableMachines, handoffLinkCandidates, linkRequestFailureMessage } = await import(
    join(dir, "link.ts")
  );
  const machines = linkableMachines({
    environments: ENVIRONMENTS,
    threadEnvironmentId: "here",
    links: LINKS,
    connect: new Map(),
  });
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/handoff_link.json", import.meta.url), `${JSON.stringify({
    environments: ENVIRONMENTS.map((one) => ({
      environmentId: one.environmentId,
      label: one.entry.target.label,
      connected: one.connection.phase === "connected",
      config: one.serverConfig,
      origins: one.entry.routes.map((each) => each.url),
    })),
    links: LINKS,
    candidates: handoffLinkCandidates(machines).map((one) => ({
      environmentId: one.environmentId, urls: one.urls,
    })),
    failures: FAILURES.map((failure) => ({ failure, said: linkRequestFailureMessage(failure) })),
  }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

// Writes tests/fixtures/catalog.json: what upstream's catalog answers to a search
// of one index, and how it refuses an index it cannot read.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Layer = await bare("effect/Layer");
const Schema = await bare("effect/Schema");
const HttpClient = await bare("effect/http/HttpClient");
const HttpClientResponse = await bare("effect/http/HttpClientResponse");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const HostProcess = await load("packages/shared/src/HostProcess.ts");
const support = await load("packages/provider-acp-registry/src/server/AcpRegistrySupport.ts");
const contracts = await load("packages/contracts/src/acpRegistry.ts");
const TestHost = await load("packages/provider-testing/src/TestProviderHost.ts");

const hash = "a".repeat(64);
const npx = (name, more = {}) => ({ npx: { package: `${name}@1.0.0`, ...more } });
const binary = (targets) => ({
  binary: Object.fromEntries(
    targets.map(([target, more = {}]) => [
      target,
      { archive: `https://example.com/${target}.tar.gz`, cmd: "./agent", ...more },
    ]),
  ),
});
const agent = (id, more = {}) => ({
  id,
  name: id,
  version: "1.0.0",
  description: "",
  distribution: npx(id),
  ...more,
});

const agents = [
  agent("alpha-agent", {
    name: "  Alpha Agent ",
    version: " 1.2.3 ",
    description: "A useful helper.",
    authors: ["Acme", "Ada"],
    license: "MIT",
    website: "https://alpha.example",
    repository: "https://example.com/alpha",
    icon: "https://example.com/alpha.svg",
  }),
  agent("alpha", { name: "Zed" }),
  agent("beta", { name: "Alphabet Beta", distribution: binary([["linux-x86_64", { sha256: hash }]]) }),
  agent("gamma", { name: "Gamma", distribution: binary([["linux-x86_64"]]) }),
  agent("delta", { name: "Delta", distribution: binary([["darwin-aarch64"]]) }),
  agent("epsilon", { name: "Epsilon", distribution: { uvx: { package: "epsilon==2.0.0" } } }),
  agent("zeta.x", { name: "Gamma", authors: ["Alpha Works"] }),
  agent("eta", { name: "éta agent", description: "mentions alpha somewhere" }),
  agent("both", {
    distribution: { ...binary([["linux-x86_64"]]), ...npx("@scope/both"), extra: {} },
    unknown: true,
  }),
  agent("Bad-Id"),
  agent("no-description", { description: undefined }),
  agent("long-description", { description: "x".repeat(1025) }),
  agent("pairs", { description: "😀".repeat(512) }),
  agent("too-many-pairs", { description: "😀".repeat(513) }),
  agent("null-license", { license: null }),
  agent("plain-http", { website: "http://example.com" }),
  agent("with-password", { website: "https://user:pass@example.com" }),
  agent("authors", { authors: Array.from({ length: 17 }, (_, n) => `a${n}`) }),
  agent("dots", { version: ".." }),
  agent("unpinned", { distribution: { npx: { package: "unpinned" } } }),
  agent("latest", { distribution: { npx: { package: "latest@latest" } } }),
  agent("bad-hash", { distribution: binary([["linux-x86_64", { sha256: "zz" }]]) }),
  agent("one-bad-target", {
    distribution: binary([["linux-x86_64"], ["darwin-aarch64", { archive: "nowhere" }]]),
  }),
  agent("nothing", { distribution: {} }),
  "not an agent",
];

const index = JSON.stringify({ version: "1.0.0", agents, other: 1 });

const searches = [
  ["", undefined, ["npm", "uv"]],
  ["   ", 3, ["npm", "uv"]],
  ["", undefined, ["npm"]],
  ["", undefined, ["uv"]],
  ["", undefined, []],
  ["alpha", undefined, ["npm", "uv"]],
  ["ALPHA AGENT", undefined, ["npm", "uv"]],
  ["alp", 1, ["npm", "uv"]],
  ["ag al", undefined, ["npm", "uv"]],
  ["lph gen", undefined, ["npm", "uv"]],
  ["acme", undefined, ["npm", "uv"]],
  ["useful helper", undefined, ["npm", "uv"]],
  ["ÉTA", undefined, ["npm", "uv"]],
  ["gamma", undefined, ["npm", "uv"]],
  ["zzz", undefined, ["npm", "uv"]],
];

const unreadable = {
  text: "not json",
  empty: "{}",
  list: "[]",
  agentsObject: JSON.stringify({ version: "1", agents: {} }),
  dotsVersion: JSON.stringify({ version: "..", agents: [] }),
  tooMany: JSON.stringify({ version: "1", agents: Array.from({ length: 513 }, () => 1) }),
};

const root = fs.mkdtempSync(path.join(os.tmpdir(), "catalog-"));
const toolchain = (managers) => {
  const directory = fs.mkdtempSync(path.join(root, "bin-"));
  for (const name of managers) {
    fs.writeFileSync(path.join(directory, name), "#!/bin/sh\n", { mode: 0o755 });
  }
  return directory;
};

const run = (body, managers, use) => {
  const client = HttpClient.make((request) =>
    Effect.succeed(HttpClientResponse.fromWeb(request, new Response(body, { status: 200 }))),
  );
  const directory = fs.mkdtempSync(path.join(root, "state-"));
  const node = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
  const layer = Layer.mergeAll(
    node,
    TestHost.layer().pipe(Layer.provide(node)),
    Layer.succeed(HostProcess.Platform, "linux"),
    Layer.succeed(HostProcess.Architecture, "x64"),
    Layer.succeed(HostProcess.LinuxLibc, "gnu"),
    Layer.succeed(HostProcess.Environment, { PATH: toolchain(managers) }),
    Layer.succeed(HttpClient.HttpClient, client),
  );
  return Effect.runPromise(
    support
      .makeAcpRegistryCatalog({
        cacheDir: directory,
        toolsDir: path.join(directory, "tools"),
        registryUrl: "https://registry.test/registry.json",
      })
      .pipe(Effect.flatMap(use), Effect.provide(layer), Effect.scoped),
  );
};

const encodeError = Schema.encodeSync(contracts.AcpRegistryOperationError);
const out = { index, searches: [], refusals: [] };
for (const [query, limit, managers] of searches) {
  const input = limit === undefined ? { query } : { query, limit };
  const result = await run(index, managers, (catalog) => catalog.search(input));
  out.searches.push({ input, managers, result });
}
for (const [name, text] of Object.entries(unreadable)) {
  const error = await run(text, ["npm"], (catalog) =>
    catalog.search({ query: "" }).pipe(Effect.flip),
  );
  out.refusals.push({
    name,
    text,
    error: JSON.parse(JSON.stringify(encodeError(support.toAcpRegistryOperationError(error)))),
  });
}
fs.rmSync(root, { recursive: true, force: true });
fs.writeFileSync(path.join(crate, "tests/fixtures/catalog.json"), `${JSON.stringify(out)}\n`);

// Records what upstream's model manifest service does, into
// tests/fixtures/manifest.json: when it fetches, what it takes and what it
// keeps, the cache file, and the Claude models that come of it.
//
// Upstream's `ModelManifest.make` runs as it is, with a scripted HTTP client
// and a test clock: nothing is fetched from anywhere.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Fiber = await bare("effect/Fiber");
const TestClock = await bare("effect/testing/TestClock");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const { HttpClient, HttpClientResponse } = await bare("effect/http");
const ModelManifest = await load("apps/server/src/provider/ModelManifest.ts");
const catalogs = await load("apps/server/src/provider/ClaudeModelCatalog.ts");
const { ServerConfig } = await load("apps/server/src/config.ts");
const ServerSettings = await load("apps/server/src/serverSettings.ts");

const bundled = JSON.parse(
  fs.readFileSync(`${process.env.TALIA_UPSTREAM}/apps/server/src/provider/model-manifest.json`),
);
const MINUTE = 60_000;
// Long after every release the bundled manifest names, so no badge of it moves.
const T0 = Date.parse("2027-01-03T00:00:00Z");
const LATER = "2027-01-02T00:00:00Z";

// A manifest is either written out or the bundled one with changes, each
// `[operation, JSON pointer, value]`, which the Rust test makes the same way.
function changed(edits) {
  const out = structuredClone(bundled);
  for (const [operation, pointer, value] of edits) {
    const keys = pointer.split("/").slice(1);
    const last = keys.pop();
    const at = keys.reduce((node, key) => node[key], out);
    if (operation === "set") at[last] = value;
    else if (operation === "push") at[last].push(value);
    else if (Array.isArray(at)) at.splice(Number(last), 1);
    else delete at[last];
  }
  return out;
}

const claude = "/providers/claudeAgent";
const slugs = bundled.providers.claudeAgent.models.map((model) => model.slug);
const at = (slug) => `${claude}/models/${slugs.indexOf(slug)}`;

const effort = {
  id: "effort",
  label: "Reasoning",
  type: "select",
  options: [
    { id: "low", label: "Low" },
    { id: "high", label: "High", isDefault: true },
    { id: "ultracode", label: "Ultracode" },
  ],
};
const profile = {
  capabilities: { optionDescriptors: [effort] },
  adapter: {
    claudeCode: { effortMap: { ultracode: "xhigh" }, fixedContextWindowTokens: 1000000 },
  },
};
const model = (slug, more = {}) => ({
  slug,
  name: slug,
  status: "current",
  profile: "p",
  ...more,
});
const small = (models = [model("claude-next")], more = {}, updatedAt = LATER) => ({
  version: 1,
  ...(updatedAt === null ? {} : { updatedAt }),
  currentModels: {},
  providers: { claudeAgent: { profiles: { p: profile }, models } },
  ...more,
});
const withProfile = (changes) => {
  const manifest = small();
  manifest.providers.claudeAgent.profiles.p = { ...profile, ...changes };
  return manifest;
};
const withCatalog = (changes) => {
  const manifest = small();
  Object.assign(manifest.providers.claudeAgent, changes);
  return manifest;
};
const descriptor = (changes) =>
  withProfile({ capabilities: { optionDescriptors: [{ ...effort, ...changes }] } });
const policy = (changes) =>
  small(undefined, {
    compatibility: [
      {
        driver: "claudeAgent",
        t3CodeRange: ">=0.0.42",
        ranges: [{ range: ">=2.1.280", status: "supported" }],
        ...changes,
      },
    ],
  });

const manifests = {
  newModel: {
    edits: [
      ["set", "/updatedAt", LATER],
      ["set", `${at("claude-opus-5-5")}/aliases`, ["opus-5.5", "claude-opus-5.5"]],
      [
        "push",
        `${claude}/models`,
        {
          slug: "claude-opus-6",
          name: "Claude Opus 6",
          shortName: "Opus 6",
          aliases: ["opus"],
          status: "current",
          releasedAt: "2027-01-01",
          profile: "opus-5-5",
          adapter: { claudeCode: { minVersion: "2.1.400" } },
        },
      ],
      ["set", `${claude}/defaults/chat`, "claude-opus-6"],
    ],
  },
  removedModel: {
    edits: [
      ["set", "/updatedAt", LATER],
      ["remove", at("claude-haiku-4-5")],
      ["remove", at("claude-opus-4-6")],
    ],
  },
  older: { value: small(undefined, {}, "2026-01-01T00:00:00Z") },
  sameDate: { value: small(undefined, {}, bundled.updatedAt) },
  undated: { value: small(undefined, {}, null) },
  unreadableDate: { value: small(undefined, {}, "soon") },
  noProviders: { value: { version: 1, updatedAt: LATER, currentModels: {} } },
  noClaude: { value: { version: 1, updatedAt: LATER, currentModels: {}, providers: {} } },
  noModels: { value: small([]) },

  // Oddities upstream takes.
  padded: {
    value: small([
      model("  claude-next ", { name: " Next ", shortName: " N ", aliases: [" next "] }),
    ]),
  },
  unknownKeys: {
    value: small([model("claude-next", { added: 1, adapter: { other: {} } })], { added: [] }),
  },
  unknownKeysInOptions: {
    value: descriptor({ added: true, options: [{ id: "low", label: "Low", added: 1 }] }),
  },
  noProfile: { value: small([model("claude-next", { profile: undefined })]) },
  bareProfile: { value: withProfile({ capabilities: undefined, adapter: undefined }) },
  nullAdapters: {
    value: (() => {
      const manifest = withProfile({ adapter: null });
      manifest.providers.claudeAgent.models[0].adapter = null;
      return manifest;
    })(),
  },
  ultracodeByDefault: {
    value: descriptor({
      options: [
        { id: "low", label: "Low" },
        { id: "ultracode", label: "Ultracode", isDefault: true },
      ],
    }),
  },
  legacy: { value: small([model("claude-next", { status: "legacy", releasedAt: "2027-01-01" })]) },
  releasedLater: { value: small([model("claude-next", { releasedAt: "2027-02-01" })]) },
  releasedUnreadable: { value: small([model("claude-next", { releasedAt: "soon" })]) },

  // Strange ones.
  version2: { value: { ...small(), version: 2 } },
  versionText: { value: { ...small(), version: "1" } },
  noCurrentModels: { value: { ...small(), currentModels: undefined } },
  currentModelsNotLists: { value: { ...small(), currentModels: { claudeAgent: "x" } } },
  providersNull: { value: { ...small(), providers: null } },
  updatedAtNumber: { value: { ...small(), updatedAt: 5 } },
  duplicateSlug: { value: small([model("claude-next"), model("claude-next")]) },
  duplicatePaddedSlug: { value: small([model("claude-next"), model(" claude-next ")]) },
  missingProfile: { value: small([model("claude-next", { profile: "q" })]) },
  unlistedDefault: { value: withCatalog({ defaults: { chat: "claude-other" } }) },
  noProfiles: { value: withCatalog({ profiles: undefined }) },
  modelsNotAList: { value: withCatalog({ models: {} }) },
  unknownStatus: { value: small([model("claude-next", { status: "preview" })]) },
  blankSlug: { value: small([model("  ")]) },
  numberSlug: { value: small([model(5)]) },
  noName: { value: small([model("claude-next", { name: undefined })]) },
  aliasesNull: { value: small([model("claude-next", { aliases: null })]) },
  blankAlias: { value: small([model("claude-next", { aliases: [" "] })]) },
  releasedNumber: { value: small([model("claude-next", { releasedAt: 5 })]) },
  badMinVersion: {
    value: small([model("claude-next", { adapter: { claudeCode: { minVersion: "latest" } } })]),
  },
  emptyVersionRange: {
    value: small([
      model("claude-next", {
        adapter: { claudeCode: { minVersion: "2.1.3", maxVersionExclusive: "2.1.3" } },
      }),
    ]),
  },
  badEffortMap: { value: withProfile({ adapter: { claudeCode: { effortMap: { max: 5 } } } }) },
  badWindow: {
    value: withProfile({ adapter: { claudeCode: { contextWindowTokens: { "1m": "x" } } } }),
  },
  badSuffixes: {
    value: withProfile({ adapter: { claudeCode: { modelSuffixes: { contextWindow: "x" } } } }),
  },
  unknownDescriptor: { value: descriptor({ type: "slider" }) },
  noOptions: { value: descriptor({ options: undefined }) },
  blankLabel: { value: descriptor({ label: " " }) },
  compatibilityFine: { value: policy({}) },
  compatibilityBadRange: { value: policy({ t3CodeRange: "newest" }) },
  compatibilityBadStatus: { value: policy({ ranges: [{ range: ">=1", status: "fine" }] }) },
  compatibilityNoRanges: { value: policy({ ranges: undefined }) },
  compatibilityBadRecommended: { value: policy({ recommendedVersion: "2.1" }) },
  compatibilityRecommendedUnsupported: { value: policy({ recommendedVersion: "2.1.1" }) },
  compatibilityRecommendedOutsideRange: {
    value: policy({ recommendedRange: ">=3", recommendedVersion: "2.1.300" }),
  },
  compatibilityBadPattern: { value: policy({ versionPattern: "(" }) },
  compatibilityPattern: { value: policy({ versionPattern: "^([0-9.]+)-x$" }) },
  list: { value: [small()] },
  number: { value: 5 },
};

const json = (name) => ({ kind: "manifest", name });
const offline = { kind: "offline" };
const step = (minutes, call, answer) => ({ at: minutes, call, ...(answer ? { answer } : {}) });
const once = (name, answer) => ({ name, steps: [step(0, "refresh", answer)] });

const scenarios = [
  ...Object.keys(manifests).map((name) => once(name, json(name))),
  once("offline", offline),
  once("notFound", { kind: "status", status: 404 }),
  once("serverError", { kind: "status", status: 500 }),
  once("noContent", { kind: "status", status: 204 }),
  once("notJson", { kind: "text", text: "<html>rate limited</html>" }),
  once("truncated", { kind: "text", text: '{"version":1,' }),
  once("nullBody", { kind: "text", text: "null" }),
  once("emptyBody", { kind: "text", text: "" }),
  once("neverAnswers", { kind: "hang" }),
  {
    name: "times",
    steps: [
      step(0, "current"),
      step(0, "refresh", offline),
      step(4, "refresh", json("newModel")),
      step(4, "onDemand", json("newModel")),
      step(4, "force", offline),
      step(10, "refresh", json("newModel")),
      step(14, "onDemand", json("removedModel")),
      step(30, "refresh", json("removedModel")),
      step(30, "onDemand", json("removedModel")),
      step(30, "force", json("older")),
      step(96, "refresh", json("older")),
      step(99, "refresh", json("newModel")),
      step(102, "refresh", offline),
      step(108, "refresh", json("noModels")),
      // The clock was set back.
      step(-60, "refresh", json("newModel")),
    ],
  },
  {
    name: "checksOff",
    checks: false,
    steps: [step(0, "refresh", json("newModel")), step(90, "force", json("newModel"))],
  },
  {
    name: "cached",
    cache: { fetchedAtMs: T0, manifest: "removedModel" },
    steps: [
      step(1, "current"),
      step(30, "refresh", offline),
      step(30, "onDemand", offline),
      step(61, "refresh", json("newModel")),
    ],
  },
  {
    name: "cachedAndOff",
    checks: false,
    cache: { fetchedAtMs: T0, manifest: "newModel" },
    steps: [step(90, "refresh", offline)],
  },
  {
    name: "cacheOlderThanBuild",
    cache: { fetchedAtMs: T0, manifest: "older" },
    steps: [step(1, "current"), step(1, "refresh", offline)],
  },
  {
    name: "cacheStrange",
    cache: { fetchedAtMs: T0, manifest: "duplicateSlug" },
    steps: [step(1, "current"), step(1, "refresh", offline)],
  },
  { name: "cacheBroken", cacheText: "{", steps: [step(1, "current")] },
  {
    name: "cacheWithoutTime",
    cache: { manifest: "newModel" },
    steps: [step(1, "current")],
  },
];

const text = (name) => {
  const made = manifests[name];
  return JSON.stringify(made.edits ? changed(made.edits) : made.value);
};

const seen = [];
function catalogIndex(catalog) {
  const text = JSON.stringify(catalog);
  const found = seen.indexOf(text);
  return found >= 0 ? found : seen.push(text) - 1;
}

async function record(scenario) {
  const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), "manifest-"));
  const cachePath = path.join(stateDir, "model-manifest.json");
  if (scenario.cacheText !== undefined) fs.writeFileSync(cachePath, scenario.cacheText);
  if (scenario.cache) {
    const { manifest, ...rest } = scenario.cache;
    fs.writeFileSync(
      cachePath,
      JSON.stringify({ ...rest, manifest: JSON.parse(text(manifest)) }),
    );
  }
  let fetches = 0;
  const urls = new Set();
  let answer = offline;
  const client = HttpClient.make((request, url) =>
    Effect.suspend(() => {
      fetches += 1;
      urls.add(url.toString());
      const reply = (body, status) =>
        Effect.succeed(HttpClientResponse.fromWeb(request, new Response(body, { status })));
      switch (answer.kind) {
        case "manifest":
          return reply(text(answer.name), 200);
        case "text":
          return reply(answer.text, 200);
        case "status":
          return reply(answer.status === 204 ? null : "no", answer.status);
        case "hang":
          return Effect.never;
        default:
          return Effect.fail(new Error("offline"));
      }
    }),
  );
  const steps = [];
  await Effect.runPromise(
    Effect.gen(function* () {
      yield* TestClock.setTime(T0);
      const service = yield* ModelManifest.make;
      for (const one of scenario.steps) {
        const now = T0 + one.at * MINUTE;
        yield* TestClock.setTime(now);
        answer = one.answer ?? offline;
        const effect = {
          current: service.current,
          refresh: service.refresh,
          force: service.forceRefresh,
          onDemand: service.refreshOnDemand,
        }[one.call];
        let manifest;
        if (answer.kind === "hang") {
          const asked = fetches;
          const fiber = yield* Effect.forkChild(effect);
          // Its deadline is set once the request is out.
          const pause = Effect.promise(() => new Promise((done) => setTimeout(done, 20)));
          while (fetches === asked) yield* pause;
          yield* pause;
          yield* TestClock.adjust("10 seconds");
          manifest = yield* Fiber.join(fiber);
        } else {
          manifest = yield* effect;
        }
        const catalog = catalogs.resolveClaudeModelCatalog(
          ModelManifest.resolveProviderCatalog(manifest, "claudeAgent", now) ?? undefined,
        );
        let cache = null;
        if (fs.existsSync(cachePath)) {
          try {
            const saved = JSON.parse(fs.readFileSync(cachePath, "utf8"));
            cache = [saved.fetchedAtMs ?? null, saved.manifest.updatedAt ?? null];
          } catch {
            cache = "unreadable";
          }
        }
        steps.push({
          ...one,
          updatedAt: manifest.updatedAt ?? null,
          fetches,
          cache,
          catalog: catalogIndex(catalog.models),
        });
      }
    }).pipe(
      Effect.scoped,
      Effect.provideService(HttpClient.HttpClient, client),
      Effect.provideService(ServerConfig, { stateDir }),
      Effect.provideService(ServerSettings.ServerSettingsService, {
        getSettings: Effect.succeed({ enableProviderUpdateChecks: scenario.checks ?? true }),
      }),
      Effect.provide(TestClock.layer()),
      Effect.provide(NodeServices.layer),
    ),
  );
  fs.rmSync(stateDir, { recursive: true, force: true });
  return { ...scenario, steps, urls: [...urls] };
}

const recorded = [];
for (const scenario of scenarios) {
  if (process.env.TRACE) console.error(scenario.name);
  recorded.push(await record(scenario));
}
fs.writeFileSync(
  `${crate}tests/fixtures/manifest.json`,
  `${JSON.stringify({
    start: T0,
    manifests,
    scenarios: recorded,
    catalogs: seen.map((text) => JSON.parse(text)),
  })}\n`,
);

// Runs upstream's own TextGeneration with provider instances in every state and
// writes down who was asked. Run by regenerate.sh, on stdin, in upstream's
// apps/server.
//
//   node --input-type=module - <out.json> < text-writer.mjs
import * as NodeFS from "node:fs";

import {
  ProviderInstanceId,
  ServerProvider,
  ServerSettings as ServerSettingsSchema,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";

import * as ProviderInstallationGate from "./src/provider/ProviderInstallationGate.ts";
import * as ProviderInstanceRegistry from "./src/provider/ProviderInstanceRegistry.ts";
import * as ServerSettings from "./src/serverSettings.ts";
import * as SourceControlProviderRegistry from "./src/sourceControl/SourceControlProviderRegistry.ts";
import * as TextGeneration from "./src/textGeneration/TextGeneration.ts";
import * as TextGenerators from "./src/textGeneration/TextGenerators.ts";

const [out] = process.argv.slice(2);
const NOW = Date.parse("2026-01-01T12:00:00Z");
const used = (...ids) => ({
  usageLimits: {
    checkedAt: "2026-01-01T00:00:00.000Z",
    windows: ids.map((id) => ({ id, kind: "other", label: id, usedPercent: 100 })),
  },
});
const model = (slug, more = {}) => ({ slug, name: slug, isCustom: false, capabilities: null, ...more });
const provider = (instanceId, driver, more = {}) => ({
  instanceId,
  driver,
  enabled: true,
  installed: true,
  version: null,
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-01-01T00:00:00.000Z",
  models: [],
  slashCommands: [],
  skills: [],
  ...more,
});

const luna = { instanceId: "codex", model: "gpt-6-luna", options: [{ id: "reasoningEffort", value: "high" }] };
const states = {
  ready: {},
  "not checked yet": { installed: false, status: "warning", auth: { status: "unknown" } },
  "not installed": { installed: false, status: "error", auth: { status: "unknown" } },
  "signed out": { status: "error", auth: { status: "unauthenticated" } },
  "signed out, but no error": { auth: { status: "unauthenticated" } },
  "an error of its own": { status: "error" },
  "used up": used("primary"),
  "only credits used up": used("individual"),
  "opens again later": {
    usageLimits: {
      checkedAt: "2026-01-01T00:00:00.000Z",
      windows: [
        { id: "primary", kind: "other", label: "a", usedPercent: 100, resetsAt: "2026-01-01T12:00:01Z" },
      ],
    },
  },
  "open again": {
    usageLimits: {
      checkedAt: "2026-01-01T00:00:00.000Z",
      windows: [
        { id: "primary", kind: "other", label: "a", usedPercent: 100, resetsAt: "2026-01-01T12:00:00Z" },
      ],
    },
  },
  off: { enabled: false, status: "disabled" },
  "writes no texts": { supportsTextGeneration: false },
  "this model writes no texts": { models: [model("gpt-6-luna", { supportsTextGeneration: false })] },
};

const cases = [];
const add = (name, providers, more = {}) =>
  cases.push({ name, settings: {}, selection: luna, project: null, providers, ...more });
const claude = provider("claudeAgent", "claudeAgent");
for (const [name, state] of Object.entries(states)) {
  add(name, [provider("codex", "codex", state), claude]);
  add(`${name}, nobody else`, [provider("codex", "codex", state)]);
  // The other way round: the one that could take over is in this state.
  add(`${name}, asked to take over`, [
    provider("codex", "codex", states["used up"]),
    provider("claudeAgent", "claudeAgent", state),
    provider("work", "claudeAgent"),
  ], { settings: { providerInstances: { work: { driver: "claudeAgent" } } } });
}
const custom = {
  providerInstances: {
    codex: { driver: "codex", config: { customModels: ["mine"] } },
    work: { driver: "claudeAgent", config: { customModels: ["glm", { slug: "glm-2" }] } },
  },
};
const codexUsedUp = provider("codex", "codex", used("primary"));
const work = provider("work", "claudeAgent");
add("the default of new threads", [codexUsedUp, work], {
  settings: { ...custom, defaultModelSelection: { instanceId: "work", model: "glm-2" } },
});
add("a default that is not the user's own", [codexUsedUp, work], {
  settings: { ...custom, defaultModelSelection: { instanceId: "work", model: "claude-opus-5-5" } },
});
add(
  "a default that writes no texts",
  [codexUsedUp, { ...work, models: [model("glm", { supportsTextGeneration: false })] }],
  { settings: { ...custom, defaultModelSelection: { instanceId: "work", model: "glm" } } },
);
add(
  "another model of the same instance",
  [
    provider("codex", "codex", {
      usageLimits: {
        checkedAt: "2026-01-01T00:00:00.000Z",
        windows: [{ id: "x", kind: "other", label: "x", usedPercent: 100, modelIds: ["gpt-6-luna"] }],
      },
    }),
  ],
  { settings: { ...custom, defaultModelSelection: { instanceId: "codex", model: "mine" } } },
);
add("the default model of the same instance", [provider("codex", "codex", used("primary"))], {
  selection: { instanceId: "codex", model: "gpt-6-astra" },
});
add(
  "one model of Claude used up",
  [provider("claudeAgent", "claudeAgent", used("seven_day_opus"))],
  { selection: { instanceId: "claudeAgent", model: "claude-opus-5-5" } },
);
add(
  "off, with another model",
  [provider("codex", "codex", states.off)],
  { settings: { ...custom, defaultModelSelection: { instanceId: "codex", model: "mine" } } },
);
const projectOff = { p: { providerInstances: { claudeAgent: { enabled: false } } } };
add("off in this project", [codexUsedUp, claude], {
  settings: { projectSettingsOverrides: projectOff },
  project: "p",
});
add("off in another project", [codexUsedUp, claude], {
  settings: { projectSettingsOverrides: projectOff },
  project: "q",
});
add("an instance named like another driver", [codexUsedUp, provider("claudeAgent", "codex"), work], {
  settings: {
    providerInstances: {
      claudeAgent: { driver: "codex" },
      work: { driver: "claudeAgent" },
    },
  },
});
add("an added agent is not asked", [codexUsedUp, provider("mine", "acpRegistry")], {
  settings: { providerInstances: { mine: { driver: "acpRegistry" } } },
});
add("Antigravity before an added instance", [codexUsedUp, work, provider("antigravity", "antigravity")], {
  settings: {
    providerInstances: { work: { driver: "claudeAgent" }, antigravity: { driver: "antigravity", enabled: true } },
  },
});
add("not available", [codexUsedUp, { ...claude, availability: "unavailable" }]);

const decodeSettings = Schema.decodeUnknownSync(ServerSettingsSchema);
const decodeProvider = Schema.decodeUnknownSync(Schema.toCodecJson(ServerProvider));

// A review guide is read by an agent, which another kind of writer cannot be.
const guides = [];
const guide = (name, providers, more = {}) =>
  guides.push({ name, settings: {}, selection: luna, project: "p", providers, ...more });
for (const each of cases) guides.push({ ...each, project: each.project ?? "p" });
const added = { providerInstances: { mine: { driver: "acpRegistry" } } };
const mine = { instanceId: "mine", model: "default" };
guide("an added agent set for guides", [provider("mine", "acpRegistry"), claude], {
  settings: added,
  selection: mine,
});
guide("an added agent set, nobody can read", [provider("mine", "acpRegistry")], {
  settings: added,
  selection: mine,
});
const cursor = { instanceId: "cursor", model: "composer-2.5" };
guide("Cursor set for guides", [provider("cursor", "cursor"), claude], { selection: cursor });
guide("Cursor set, nobody can read", [provider("cursor", "cursor")], { selection: cursor });
guide("Cursor is not taken over by Cursor", [codexUsedUp, provider("cursor", "cursor")]);
const keyed = {
  textGenerators: { key: { kind: "openaiCompatible", baseUrl: "http://127.0.0.1:1/v1" } },
};
const key = { instanceId: "key", model: "some-model" };
guide("a model API set for guides", [claude], { settings: keyed, selection: key });
guide("a model API set, nobody can read", [], { settings: keyed, selection: key });

const run = (entry, operation) =>
  Effect.gen(function* () {
    yield* TestClock.setTime(NOW);
    const asked = [];
    const instances = entry.providers.map(decodeProvider).map((snapshot) => ({
      instanceId: snapshot.instanceId,
      driverKind: snapshot.driver,
      investigatesCheckout: ["codex", "claudeAgent"].includes(snapshot.driver),
      snapshot: { getSnapshot: Effect.succeed(snapshot) },
      textGeneration: {
        generateBranchName: (input) => {
          asked.push(input.modelSelection);
          return Effect.succeed({ branch: "x" });
        },
        generateReviewGuide: (input) => {
          asked.push(input.modelSelection);
          return Effect.succeed({ stops: [] });
        },
      },
    }));
    const service = yield* TextGeneration.make.pipe(
      Effect.provide(
        Layer.mergeAll(
          Layer.succeed(ProviderInstanceRegistry.ProviderInstanceRegistry, {
            listInstances: Effect.succeed(instances),
            getInstance: (id) => Effect.succeed(instances.find((it) => it.instanceId === id)),
          }),
          Layer.succeed(SourceControlProviderRegistry.SourceControlProviderRegistry, {}),
          Layer.succeed(TextGenerators.TextGenerators, {
            runner: (id) => Effect.succeed(entry.settings.textGenerators?.[id] && {}),
          }),
          Layer.succeed(ProviderInstallationGate.ProviderInstallationGate, {
            execute: (_id, effect) => effect,
          }),
          Layer.succeed(ServerSettings.ServerSettingsService, {
            getSettings: Effect.succeed(decodeSettings(entry.settings)),
          }),
        ),
      ),
    );
    const done = yield* service[operation]({
        cwd: "/",
        message: "hello",
        modelSelection: { ...entry.selection, instanceId: ProviderInstanceId.make(entry.selection.instanceId) },
        projectId: entry.project,
      }).pipe(Effect.flip, Effect.exit);
    return { asked, error: Exit.isSuccess(done) ? done.value.detail : null };
  }).pipe(Effect.provide(TestClock.layer()));

const written = async (list, operation) => {
  const done = [];
  for (const entry of list) {
    const { asked, error } = await Effect.runPromise(run(entry, operation));
    done.push({ ...entry, asked: asked[0] ?? null, error });
  }
  return done;
};
const recorded = {
  now: NOW,
  cases: await written(cases, "generateBranchName"),
  guides: await written(guides, "generateReviewGuide"),
};
NodeFS.writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);

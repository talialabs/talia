// Runs upstream's `mergeProviderSnapshot` over pairs of snapshots, all
// invented, and records what the merged one differs in from the new one:
//   . scripts/upstream-env.sh
//   node crates/talia-providers/tests/oracle/merge.mjs
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";

const here = path.dirname(fileURLToPath(import.meta.url));
const server = path.join(process.env.TALIA_UPSTREAM, "apps/server");
const registry = await import(pathToFileURL(path.join(server, "src/provider/ProviderRegistry.ts")).href);

// `null` takes a field away; an object goes in field by field.
const patch = (base, changes) => {
  const out = structuredClone(base);
  for (const [key, value] of Object.entries(changes)) {
    if (value === null) delete out[key];
    else if (typeof value === "object" && !Array.isArray(value) && out[key])
      out[key] = patch(out[key], value);
    else out[key] = structuredClone(value);
  }
  return out;
};

const select = (currentValue, options = ["low", "high"]) => ({
  optionDescriptors: [
    {
      id: "effort",
      label: "Effort",
      type: "select",
      options: options.map((id) => ({ id, label: id })),
      ...(currentValue === undefined ? {} : { currentValue }),
    },
  ],
});
const model = (slug, more = {}) => ({ slug, name: slug, isCustom: false, capabilities: {}, ...more });

const previous = {
  instanceId: "one",
  driver: "claudeAgent",
  enabled: true,
  installed: true,
  status: "ready",
  auth: { status: "authenticated", type: "kind", email: "a@example.invalid" },
  checkedAt: "2026-12-22T10:00:00.000Z",
  models: [
    model("a", { isDefault: true, aliases: ["best"], capabilities: select("high") }),
    model("b", { subProvider: "gone" }),
    model("own", { isCustom: true }),
  ],
  slashCommands: [{ name: "compact" }],
  skills: [{ name: "s", path: "/s/SKILL.md", enabled: true }],
};
const next = {
  ...previous,
  checkedAt: "2026-12-22T10:01:00.000Z",
  message: "what the check said",
  models: [],
  slashCommands: [],
  skills: [],
};

const cases = [];
const add = (name, before, after) => {
  const was = patch(previous, before);
  const now = patch(next, after);
  const merged = JSON.parse(JSON.stringify(registry.mergeProviderSnapshot(was, now)));
  const differs = {};
  for (const key of new Set([...Object.keys(now), ...Object.keys(merged)])) {
    if (!isDeepStrictEqual(now[key], merged[key])) differs[key] = merged[key] ?? null;
  }
  cases.push({ name, previous: before, next: after, differs });
};

const drivers = [
  "claudeAgent",
  "codex",
  "antigravity",
  "opencode",
  "pi",
  "kiro",
  "acpRegistry",
  "cursor",
  "grok",
];
const extras = {
  claudeAgent: [{}, { modelsIncomplete: true }],
  acpRegistry: [{}, { nativeSessions: true }],
};

// What is kept of a list that a new check does not give.
for (const driver of drivers) {
  for (const status of ["ready", "warning", "error"]) {
    for (const auth of ["authenticated", "unauthenticated", "unknown"]) {
      for (const [installed, enabled] of [[true, true], [false, true], [true, false]]) {
        for (const extra of extras[driver] ?? [{}]) {
          const name = [driver, status, auth, installed, enabled, ...Object.keys(extra)].join(" ");
          const changes = { driver, status, installed, enabled, auth: { status: auth }, ...extra };
          add(name, { driver }, changes);
        }
      }
    }
  }
}

// A list that names some of them.
const listed = [model("a", { aliases: ["new"], capabilities: select(undefined) }), model("d")];
for (const driver of drivers) {
  for (const status of ["ready", "warning"]) {
    add(`${driver} ${status} lists some`, { driver }, { driver, status, models: listed });
    add(
      `${driver} ${status} lists some, needs an update`,
      { driver },
      { driver, status, models: listed, updateRequiredModels: [{ slug: "b" }] },
    );
    add(
      `${driver} ${status} lists some, a source is gone`,
      { driver },
      {
        driver,
        status,
        models: listed,
        subProviders: [{ name: "gone", unavailableReason: "signed out" }],
      },
    );
    add(
      `${driver} ${status} lists none, a source is gone`,
      { driver },
      { driver, status, subProviders: [{ name: "gone", unavailableReason: "signed out" }] },
    );
  }
}
add("a default of its own", {}, { models: [model("a"), model("d", { isDefault: true })] });
add("a choice that is not offered", {}, { models: [model("a", { capabilities: select(undefined, ["low"]) })] });
add("a choice of its own", {}, { models: [model("a", { capabilities: select("low") })] });

// The list that stayed is offered until the check after it.
const failed = { status: "error", models: [] };
add("retained, the same check again", { ...failed, models: previous.models, modelsRetained: true, checkedAt: next.checkedAt }, failed);
add("retained, the next check", { ...failed, models: previous.models, modelsRetained: true }, failed);

add("another way to pay", {}, { ...failed, auth: { subscriptionSharing: true } });

// The instance now runs another driver: what is kept goes by the new one.
for (const [before, after] of [
  ["claudeAgent", "codex"],
  ["codex", "claudeAgent"],
  ["opencode", "cursor"],
]) {
  for (const [status, installed, enabled] of [["ready", true, true], ["warning", false, true], ["disabled", false, false]]) {
    add(
      `${before} turned ${after}, ${status}`,
      { driver: before },
      { driver: after, status, installed, enabled, models: listed },
    );
  }
}

// Antigravity's health check signs in to nothing.
const google = { driver: "antigravity" };
const unknown = { driver: "antigravity", status: "warning", auth: { status: "unknown" } };
add("google saved", google, unknown);
add("google saved, no type", google, patch(unknown, { auth: { type: null, email: null } }));
add("google saved, another type", google, patch(unknown, { auth: { type: "other" } }));
add("google saved, not installed", google, { ...unknown, installed: false });
add("google saved, not installed, broken", google, { ...unknown, installed: false, status: "error" });
add("google saved, broken", google, { ...unknown, status: "error" });
add("google saved, off", google, { ...unknown, enabled: false });
add("google saved, with limits", google, {
  ...unknown,
  auth: { status: "unknown", email: "b@example.invalid" },
  usageLimits: { windows: [], checkedAt: next.checkedAt },
});
add("google, never signed in", { ...google, auth: { status: "unknown" } }, unknown);

const file = path.join(here, "../fixtures/merge.json");
const lines = cases.map((c) => JSON.stringify(c)).join(",\n");
fs.writeFileSync(file, `{"previous":${JSON.stringify(previous)},\n"next":${JSON.stringify(next)},\n"cases":[\n${lines}\n]}\n`);
console.log(`${cases.length} cases`);

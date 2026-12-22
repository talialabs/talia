// What the provider list says about a Codex with a ChatGPT login: its limits,
// the defaults of its configuration and the skills of a folder. Then a title
// that Codex writes, and `/compact`.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { createProject, sendMessage, turnIsKept, watchThread } from "./shared/flows.mjs";

const effort = (reasoningEffort) => ({ reasoningEffort, description: "" });
const model = (slug, more) => ({
  id: slug,
  model: slug,
  displayName: slug.toUpperCase(),
  description: "",
  hidden: false,
  isDefault: false,
  defaultReasoningEffort: "medium",
  supportedReasoningEfforts: [effort("low"), effort("medium")],
  inputModalities: ["text"],
  serviceTiers: [{ id: "priority", name: "Fast", description: "1.5x speed" }],
  ...more,
});
const skill = (name, cwd) => ({
  name,
  description: `Does ${name}`,
  shortDescription: null,
  path: `/skills/${name}/SKILL.md`,
  scope: "repo",
  enabled: true,
  interface: { displayName: name.toUpperCase(), shortDescription: "Short" },
  dependencies: null,
  cwd,
});

export default {
  title: "codex in the provider list",
  priority: 2,
  codex: true,
  racing: { "thread.metadata-updated": "the title is written beside the first turn" },
  async run(t) {
    const home = join(dirname(t.project), "home", ".codex");
    mkdirSync(home, { recursive: true });
    // As if this app-server had just written it.
    writeFileSync(join(home, "models_cache.json"), JSON.stringify({ fetched_at: "2099-01-01T00:00:00Z" }));
    const limits = (more) => ({
      rateLimits: { limitId: "other", planType: "promax", primary: { usedPercent: 1 } },
      rateLimitsByLimitId: {
        codex: {
          limitId: "codex",
          primary: { usedPercent: 12, windowDurationMins: 10080, resetsAt: 4102444800 },
          secondary: { usedPercent: 101, windowDurationMins: 300, resetsAt: null },
          individualLimit: { limit: "1", used: "1", remainingPercent: 40, resetsAt: 4102444800 },
        },
      },
      rateLimitResetCredits: { availableCount: 2, credits: [
        { id: "a", resetType: "codexRateLimits", grantedAt: 1, status: "available", expiresAt: 4102444800 },
        { id: "b", resetType: "codexRateLimits", grantedAt: 1, status: "available", expiresAt: 4070908800 },
        { id: "c", resetType: "codexRateLimits", grantedAt: 1, status: "redeemed", expiresAt: 5 },
      ] },
      accountId: " workspace-1 ",
      ...more,
    });
    const answers = {
      "account/read": { account: { type: "chatgpt", email: "someone@localhost", planType: "pro" }, requiresOpenaiAuth: true },
      "account/rateLimits/read": limits(),
      "config/read": { config: { service_tier: "fast", daybreak: true }, origins: {} },
      "model/list": {
        data: [
          model("gpt-parity", { isDefault: true, availableAccessPrograms: { cyber: ["standard", "daybreakRed", "daybreakBlue"] } }),
          model("gpt-6-astra", { inputModalities: ["text", "audio"], availableAccessPrograms: { cyber: ["daybreakRed"] } }),
          model("gpt-plain", { serviceTiers: [], supportedReasoningEfforts: [] }),
        ],
        nextCursor: null,
      },
      "skills/list": { data: [{ cwd: t.project, skills: [skill("folder", t.project)], errors: [] }, { cwd: "/elsewhere", skills: [skill("other", "/elsewhere")], errors: [] }] },
    };
    const answer = (more = {}) => writeFileSync(join(home, "parity-answers.json"), JSON.stringify({ ...answers, ...more }));
    answer();

    await t.connect();
    const config = await t.subscribe("the config", "subscribeServerConfig", {}, { recorded: false });
    await config.waitFor((item) => item.type === "snapshot", "the snapshot");
    const providers = async (label) => {
      const again = await t.subscribe(label, "subscribeServerConfig", {}, { recorded: false });
      const { config: current } = await again.waitFor((item) => item.type === "snapshot", "the snapshot");
      await again.close();
      const { auth, status, message, models, skills, slashCommands, usageLimits, updateRequiredModels, compatibilityAdvisory } = current.providers.find((it) => it.instanceId === "codex");
      t.record(label, {
        auth, status, message, models, skills, slashCommands, usageLimits, updateRequiredModels, compatibilityAdvisory,
      });
    };
    const refresh = (label, more) => t.call(label, "server.refreshProviders", { instanceId: "codex", omitProviders: true, ...more });
    await refresh("check");
    await providers("with a login");
    for (const [label, more] of [
      ["limits that are refused", { "account/rateLimits/read": { error: { code: -32600, message: "no" } } }],
      ["limits of another endpoint", { "config/read": { config: { openai_base_url: "http://localhost:1/v1?x" }, origins: {} } }],
      ["a plan that is not known", { "account/rateLimits/read": limits({ rateLimits: { planType: "unknown" }, rateLimitsByLimitId: null, rateLimitResetCredits: null, accountId: null }) }],
      ["no configuration", { "config/read": { error: { code: -32600, message: "no" } } }],
      ["an api key", { "account/read": { account: { type: "apiKey" }, requiresOpenaiAuth: true } }],
      ["programs turned off", {
        "account/read": { account: { type: "apiKey" }, requiresOpenaiAuth: true },
        "config/read": { config: { features: { api_key_cyber_access_programs: false } }, origins: {} },
      }],
      ["no login", { "account/read": { account: null, requiresOpenaiAuth: true } }],
    ]) {
      answer(more);
      await refresh(`check: ${label}`);
      await providers(label);
    }
    answer();
    await refresh("check again");
    answer({ "account/rateLimits/read": limits({ rateLimitsByLimitId: null, rateLimits: { planType: "go", primary: { usedPercent: 3 }, secondary: { usedPercent: 0 } } }) });
    await refresh("only the limits", { limitsOnly: true });
    await providers("after only the limits");
    const folder = await t.call("the folder", "server.refreshProviders", {
      instanceId: "codex", cwd: t.project, workspaceSnapshotsOnDemand: true,
    }, { recorded: false });
    t.record("the skills of the folder", folder.value?.providers?.[0]?.workspaceSnapshots?.map(({ cwd, skills }) => ({ cwd, skills })) ?? null);

    // Before the settings change: the server reads them again then, and folds the
    // settings of its projects into them if it has any.
    const projectId = await createProject(t);
    await t.call("texts by codex", "server.updateSettings", {
      patch: { textGenerationModelSelection: { instanceId: "codex", model: "gpt-gone", options: [{ id: "reasoningEffort", value: "high" }] } },
    });
    const launch = async (name, text) => {
      const threadId = t.id(name);
      await t.call(`launch ${name}`, "orchestration.launchThread", {
        commandId: t.id(`launch-${name}`),
        creationSource: "web",
        threadId,
        projectId,
        title: text,
        generateTitle: true,
        modelSelection: { ...t.model, model: "gpt-parity" },
        runtimeMode: "full-access",
        interactionMode: "default",
        workspaceStrategy: { type: "root" },
        initialMessage: { messageId: t.id(`message-${name}`), text, attachments: [] },
      });
      return threadId;
    };
    const threadId = await launch("titled", "PARITY WAIT and say hello");
    // Subscribe while codex has the prompt and has said nothing yet.
    await t.codexReceived((entry) => entry.method === "turn/start", "the first turn");
    await t.settle();
    const thread = await watchThread(t, threadId);
    t.releaseCodex();
    await turnIsKept(thread, "completed", 1);
    await t.codexReceived((entry) => entry.exec, "the question for a title");
    await t.settle();
    const [asked] = t.codexLog().filter((entry) => entry.exec);
    t.record("how codex is asked for a title", asked);
    await sendMessage(t, threadId, "compact", "/compact");
    await turnIsKept(thread, "completed", 2);
    await t.settle();
    await thread.close();
    await config.close();
  },
};

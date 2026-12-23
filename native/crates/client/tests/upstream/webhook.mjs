// Writes expected/webhook.json: what the web app's own code saves for made-up webhook forms, which
// templates it takes, and how it writes a webhook's address. Needs `. scripts/upstream-env.sh`, then
// `node webhook.mjs`.
import { writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const logic = source("apps/web/src/components/settings/scheduledTasksSettings.logic.ts");
const take = (name) => {
  const [text] = logic.match(new RegExp(`^export function ${name}\\([\\s\\S]*?^\\}`, "m"));
  return stripTypeScriptTypes(text).replace(/^export /, "");
};

const component = source("apps/web/src/components/settings/ScheduledTasksSettings.tsx");
const [variant] = component.match(/^function deliveryOutcomeVariant\([\s\S]*?^\}/m);
const deliveryOutcomeVariant = new Function(`return ${stripTypeScriptTypes(variant)}`)();
const [labels] = logic.match(/^const WEBHOOK_DELIVERY_LABELS[\s\S]*?^\};/m);
const msg = (words, ...filled) => {
  if (typeof words === "string") return words;
  // `msg({ context })` gives the tag of the words that follow it.
  if (!Array.isArray(words)) return msg;
  return words.reduce((all, part, at) =>
    all + part + (at < filled.length ? Object.values(filled[at])[0] : ""), "");
};
const mSourceWords = (said) => said;
const webhookDeliveryLabel = new Function("msg", "mSource",
  `${stripTypeScriptTypes(labels)}\n${take("webhookDeliveryLabel")}\nreturn webhookDeliveryLabel;`)(msg, mSourceWords);
const outcomes = ["accepted", "dispatch_failed", "duplicate", "coalesced", "filtered",
  "rejected_signature", "disabled", "rate_limited", "expired", "something_newer"];

let seed = 7;
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const one = (values) => values[Math.floor(random() * values.length)];
const often = (usual, values) => (random() < 0.8 ? usual : one(values));

const templates = ["", "{{body.id}}", "{{ headers.delivery-id }}", "{{query.a}}-{{body}}",
  "{{request}}", "x{{body.a.b}}y", "{{body.}}", "{{body..a}}", "{{nothing}}", "{{body.id}} {{",
  "}}{{body.id}}", "{{{body.id}}}", "{{body.a{b}}", "body.id", "{{ request }}", "{{request.a}}",
  "{{body. }}", "{{body . a}}"];
const paths = ["body.action", " headers.x-event ", "query", "body.items.[].name", "body.", "",
  "url.a", "bodyx", "body. a"];
const values = ["opened", "", " a, b ,,c ", ",", "x y"];
const ops = ["equals", "notEquals", "in", "startsWith", "exists"];

let output;
await withPackages(async (dir) => {
  const load = (path) => import(pathToFileURL(join(dir, "packages", path)));
  const hook = await load("client-runtime/src/scheduledTaskWebhook.ts");
  const where = await load("client-runtime/src/webhookAddress.ts");
  const contracts = await load("contracts/src/scheduledTask.ts");
  const names = ["parseMaxDeliveryAge", "parseWebhookFilterDrafts", "webhookDedupeDraftChanged",
    "webhookFilterDraftsChanged"];
  const made = new Function(...names, "isWebhookDedupeTemplate", "MAX_WEBHOOK_DELIVERY_AGE_MINUTES",
    "mSource", "msg", `${take("toDateTimeLocalValue")}\n${take("scheduleDraftErrors")}\n${take("scheduleFromDraft")}
    return { scheduleDraftErrors, scheduleFromDraft };`);
  // gt's own tagged message is a tree of words and names, written out here the same way.
  const mSource = (said) => typeof said === "string" ? said
    : said.tree.map((part) => Array.isArray(part) ? said.values[part[0]] : part).join("");
  const gt = { msg, mSource };
  const { scheduleDraftErrors, scheduleFromDraft } = made(...names.map((name) => hook[name]),
    contracts.isWebhookDedupeTemplate, contracts.MAX_WEBHOOK_DELIVERY_AGE_MINUTES, gt.mSource, gt.msg);

  const saved = () => {
    const type = one(["webhook", "webhook", "webhook", "interval"]);
    if (type !== "webhook") return { type, everyMs: 900000 };
    const schedule = { type, signature: null };
    if (random() < 0.4) {
      schedule.signature = { header: "x-sign", encoding: one(["hex", "base64"]), prefix: one(["", "v1="]) };
    }
    if (random() < 0.3) schedule.maxDeliveryAgeMinutes = one([null, 30]);
    if (random() < 0.4) {
      schedule.dedupe = one([{}, { replayKey: "{{body.id}}" },
        { coalesceKey: "{{body.pr}}", coalesceWindowSeconds: 60 }]);
    }
    if (random() < 0.4) {
      schedule.filters = one([[], [{ path: "body.action", op: "in", value: ["opened", "reopened"] }],
        [{ path: "headers.x", op: "exists" }, { path: "body.a", op: "equals", value: "1" }]]);
    }
    return schedule;
  };

  const saves = [];
  for (let at = 0; at < 600; at += 1) {
    const schedule = random() < 0.2 ? null : saved();
    const liveType = schedule === null ? null : often(schedule.type, ["webhook", "interval"]);
    const hasSecret = random() < 0.5;
    const webhook = schedule?.type === "webhook" ? schedule : undefined;
    const filters = hook.webhookFilterDrafts(webhook?.filters);
    const dedupe = hook.webhookDedupeDraft(webhook?.dedupe);
    const signature = webhook?.signature;
    const draft = {
      scheduleMode: "webhook",
      signatureEnabled: often(Boolean(signature), [true, false]),
      signatureHeader: often(signature?.header ?? "x-hub-signature-256", ["", " x-other "]),
      signatureEncoding: often(signature?.encoding ?? "hex", ["hex", "base64"]),
      signaturePrefix: often(signature?.prefix ?? "sha256=", ["", " p "]),
      signatureSecret: often("", ["made-up", "  ", " padded "]),
      maxDeliveryAgeMinutes: often(String(webhook?.maxDeliveryAgeMinutes ?? ""),
        ["", " 5 ", "0", "1441", "1440", "2.5", "3.0", "abc", "-1"]),
      ...dedupe,
      replayKey: often(dedupe.replayKey, templates),
      coalesceKey: often(dedupe.coalesceKey, templates),
      coalesceWindowSeconds: often(dedupe.coalesceWindowSeconds, ["", "9", "10", "3600", "3601", " 120 ", "11.5", "x"]),
      savedFilters: filters,
      filters: often(filters, [[], [...filters, { id: "n", path: one(paths), op: one(ops), value: one(values) }],
        [{ id: "a", path: one(paths), op: one(ops), value: one(values) }], filters.slice(1)]),
    };
    const sendAll = hook.cannotInheritWebhookSettings(schedule?.type, liveType ?? undefined);
    const secretKept = liveType === "webhook" && hasSecret;
    let result;
    const parsed = sendAll || hook.webhookFilterDraftsChanged(draft.savedFilters, draft.filters)
      ? hook.parseWebhookFilterDrafts(draft.filters, gt.mSource)
      : null;
    if (parsed && "error" in parsed) {
      result = { error: parsed.error };
    } else {
      const made = scheduleFromDraft(draft, gt.mSource, sendAll);
      if (made === null) {
        result = { error: scheduleDraftErrors(draft, gt.mSource)[0].description };
      } else if (made.signature && (!made.signature.header || (!made.signature.secret && !secretKept))) {
        result = { error: "Enter the signature header and secret." };
      } else {
        result = { schedule: made };
      }
    }
    saves.push({ saved: schedule, liveType, hasSecret, choices: {
      signature: draft.signatureEnabled, base64: draft.signatureEncoding === "base64",
      ops: draft.filters.map((filter) => filter.op),
    }, texts: {
      maxAge: draft.maxDeliveryAgeMinutes, replayKey: draft.replayKey, coalesceKey: draft.coalesceKey,
      window: draft.coalesceWindowSeconds, header: draft.signatureHeader, prefix: draft.signaturePrefix,
      secret: draft.signatureSecret, filters: draft.filters.map((filter) => [filter.path, filter.value]),
    }, result });
  }

  const path = "/api/webhooks/tasks/t1/made-up";
  const addresses = [];
  for (const [url, origin] of [["https://hooks.example.test/t1/made-up", "http://127.0.0.1:3773"],
    [null, "http://127.0.0.1:3773"], [null, "http://localhost:3773"], [null, "http://[::1]:3773"],
    [null, "https://tower.example.test"], [null, "http://192.0.2.7:3773/"], [null, "http://127.8.0.1"]]) {
    const said = where.webhookAddress({ path, url, hasSecret: false }, origin, gt.mSource);
    addresses.push({ path, url, origin, address: said.address, copyable: said.copyable,
      here: said.note === null ? null : said.note.startsWith("Only this computer") });
  }
  output = {
    templates: templates.map((template) => [template, contracts.isWebhookDedupeTemplate(template)]),
    addresses,
    outcomes: outcomes.flatMap((outcome) => [false, true].map((pendingWindow) => ({
      outcome, pendingWindow,
      label: webhookDeliveryLabel({ outcome, pendingWindow }, mSourceWords),
      tone: deliveryOutcomeVariant(pendingWindow ? "coalesced" : outcome),
    }))),
    saves,
  };
});
writeFileSync(new URL("expected/webhook.json", import.meta.url), `${JSON.stringify(output)}\n`);

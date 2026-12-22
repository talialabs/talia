// A scheduled task started from outside: its URL, what a sender is told for a
// wrong token, a wrong signature, a filtered request and a run, the delivery
// log, a new URL and a paused task.
import { createHmac } from "node:crypto";

import { createProject, synchronized, threadPayload, turnEnds } from "./shared/flows.mjs";

const SECRET = "parity-signing-secret";

export default {
  title: "a webhook task and its deliveries",
  priority: 2,
  covers: [
    "rpc:scheduledTasks.rotateWebhookToken",
    "rpc:scheduledTasks.listWebhookDeliveries",
    "rpc:scheduledTasks.getWebhookDelivery",
  ],
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const threadId = t.id("thread");
    await t.call("launch thread", "orchestration.launchThread", {
      commandId: t.id("launch"),
      creationSource: "web",
      threadId,
      projectId,
      title: "Reviews",
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "root" },
      initialMessage: { messageId: t.id("message-1"), text: "PARITY hello", attachments: [] },
    });
    // Only watched: what its first answer holds depends on how far the turn is.
    const thread = await t.subscribe("thread", "orchestration.subscribeThread", threadPayload(threadId), {
      recorded: false,
    });
    await thread.waitFor(synchronized, "synchronized");
    await turnEnds(thread, "completed", 1);
    await t.settle();

    const taskId = `scheduled-task:${t.id("hook")}`;
    const signature = { header: "X-Hub-Signature-256", encoding: "hex", prefix: "sha256=" };
    const task = (schedule) => ({
      id: taskId,
      title: "Review a pull request",
      prompt: "PARITY hello. Review {{body.pull_request.url}} ({{headers.x-github-event}})",
      enabled: true,
      schedule: { type: "webhook", ...schedule },
      projectId,
      threadId,
      workspaceStrategy: { type: "root" },
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
    });
    await t.call("a signature without a secret", "scheduledTasks.upsert", task({ signature }));
    await t.call(
      "save",
      "scheduledTasks.upsert",
      task({
        signature: { ...signature, secret: SECRET },
        filters: [{ path: "body.action", op: "in", value: ["opened", "reopened"] }],
      }),
    );
    const token = () =>
      t.database("SELECT webhook_token FROM scheduled_tasks WHERE task_id = ?", taskId)[0]?.webhook_token;
    const first = token();
    t.record("the URL's token", { token: first });

    const url = (held, id = taskId) => `/api/hooks/${encodeURIComponent(id)}/${held}`;
    const body = (action) =>
      JSON.stringify({ action, pull_request: { url: "https://example.com/pull/45" } });
    const sign = (text) => `sha256=${createHmac("sha256", SECRET).update(text).digest("hex")}`;
    const send = (label, text, { path = url(token()), signed = sign(text), method = "POST" } = {}) =>
      t.http(label, {
        method,
        path,
        ...(method === "GET" || method === "HEAD" ? {} : { body: text }),
        headers: {
          "content-type": "text/plain",
          "x-github-event": "pull_request",
          "x-hub-signature-256": signed,
          authorization: "Bearer not-for-the-log",
        },
        auth: false,
      });

    await send("a wrong token", body("opened"), { path: url("nope") });
    await send("an unknown hook", body("opened"), { path: url(first, "scheduled-task:none") });
    await send("a wrong signature", body("opened"), { signed: "sha256=00" });
    await send("a filtered request", body("closed"));
    await send("a probe", body("opened"), { method: "HEAD" });
    await send("another method", body("opened"), { method: "DELETE" });

    const accepted = await send("a request that runs", body("opened"));
    await turnEnds(thread, "completed", 2);
    await t.settle();
    const deliveryId = accepted.body?.deliveryId;
    // The frame around a request's values is drawn by chance.
    const sent = t.database(
      "SELECT rendered_prompt FROM scheduled_task_webhook_deliveries WHERE delivery_id = ?",
      deliveryId,
    )[0]?.rendered_prompt;
    const frame = /webhook-data-([0-9a-f]{12})/.exec(sent ?? "")?.[1];
    t.record("the frame", { secret: frame });

    const list = (label) =>
      t.call(label, "scheduledTasks.listWebhookDeliveries", { id: taskId, acceptAnyOutcome: true });
    await list("the deliveries");
    await t.call("the old outcomes only", "scheduledTasks.listWebhookDeliveries", { id: taskId });
    await t.call("one delivery", "scheduledTasks.getWebhookDelivery", { id: taskId, deliveryId });
    await t.call("no such delivery", "scheduledTasks.getWebhookDelivery", {
      id: taskId,
      deliveryId: "delivery:none",
    });

    await t.call("rotate", "scheduledTasks.rotateWebhookToken", { id: taskId });
    t.record("the new token", { token: token() });
    await send("the old URL", body("opened"), { path: url(first) });
    await t.call("pause", "scheduledTasks.setEnabled", { id: taskId, enabled: false });
    await send("a paused task", body("opened"));
    await t.call("run now", "scheduledTasks.runNow", { id: taskId });
    await list("after the pause");
    await t.call("delete", "scheduledTasks.delete", { id: taskId });
    await send("a deleted task", body("opened"), { path: url(first) });
    await t.call("rotate a deleted task", "scheduledTasks.rotateWebhookToken", { id: taskId });
    await thread.close();
  },
};

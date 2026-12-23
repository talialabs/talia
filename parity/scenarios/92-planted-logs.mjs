// What a person types into a form that holds a secret, with every other field of it wrong in
// turn, and hosts that repeat all they were sent. The secret may be in the file it is kept in
// and in no log, trace, argument or other answer.
import { execFileSync } from "node:child_process";
import { once } from "node:events";
import { chmodSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join, relative } from "node:path";

import { createProject, createThread } from "./shared/flows.mjs";

/** No secret of a known shape: only care keeps it out of a log. */
const word = (name) => `Zanzibar${name}Umbrella`;

const inputs = (host, threadId, folder) => {
  const s = word;
  const away = `http://person:${s("clone")}@${host}`;
  return {
    webhook: ["scheduledTasks.upsert", { id: "scheduled-task:t160", title: "t", prompt: "p", projectId: "PROJECT", threadId, enabled: true, workspaceStrategy: { type: "root" }, modelSelection: "MODEL", runtimeMode: "full-access", interactionMode: "default", schedule: { type: "webhook", signature: { header: "X-Sig", encoding: "hex", prefix: "sha256=", secret: s("webhook") } } }],
    linear: ["issueTrackers.connect", { tracker: "linear", addAccount: true, token: s("linear") }],
    jira: ["issueTrackers.connect", { tracker: "jira", token: s("jira"), fields: { site: `http://${host}`, email: "a@example.invalid" } }],
    link: ["peerLinks.link", { url: `http://${host}`, pairingCode: s("link"), access: "full-access" }],
    linkUrl: ["peerLinks.link", { url: `http://${host}/pair#token=${s("linkurl")}`, pairingCode: "ABC", access: "full-access" }],
    pasted: ["secrets.storePasted", { threadId, value: s("pasted") }],
    pastedNoThread: ["secrets.storePasted", { threadId: "nobody", value: s("pastednobody") }],
    answer: ["secrets.answerRequest", { threadId, turnItemId: "nothing", answer: { type: "save", secret: s("answer") } }],
    answers: ["secrets.answerRequest", { threadId, turnItemId: "nothing", answer: { type: "save", values: { a: s("answers") } } }],
    signIn: ["provider.auth.respond", { instanceId: "codex", flowId: "f", interactionId: "i", response: { type: "credentials", values: { apiKey: s("signin") } } }],
    callback: ["provider.auth.complete", { instanceId: "codex", flowId: "f", callbackUrl: `http://localhost:1455/x?code=${s("callback")}` }],
    mcpCallback: ["mcpGateway.signIn.complete", { serverName: "kept", flowId: "f", callbackUrl: `http://localhost:1455/x?code=${s("mcpcallback")}` }],
    eas: ["device.easAccount", { hostId: "h", accessToken: s("eas") }],
    simlock: ["device.simlockIdentity", { gatewayUrl: `http://${host}`, hostId: "h", agentToken: s("simlock") }],
    otlp: ["server.checkOtlpEndpoint", { signal: "traces", url: `http://person:${s("otlp")}@${host}/v1/traces` }],
    clone: ["sourceControl.cloneRepository", { remoteUrl: `${away}/a/b.git`, destinationPath: join(folder, "cloned") }],
    terminal: ["terminal.open", { threadId, terminalId: "t1", cwd: folder, env: { MY_KEY: s("terminal") }, cols: 80, rows: 24 }],
    speech: ["server.updateSettings", { patch: { cloudSpeechCredentials: { openai: s("speech") } } }],
    usage: ["server.updateSettings", { patch: { usageLimitSources: { u: { kind: "http", url: `http://${host}`, managementKey: s("usage"), enabled: true } } } }],
    text: ["server.updateSettings", { patch: { textGenerators: { g: { kind: "openaiCompatible", label: "g", baseUrl: `http://${host}/v1`, apiKey: s("text"), enabled: true } } } }],
    otlpKept: ["server.updateSettings", { patch: { observability: { otlpTracesUrl: `http://person:${s("otlpkept")}@${host}/v1/traces` } } }],
    instance: ["server.updateSettings", { patch: { providerInstances: { mine: { driver: "codex", displayName: "m", enabled: true, environment: [{ name: "MINE", value: s("instance"), sensitive: true }] } } } }],
    mcp: ["server.updateSettings", { patch: { mcpServers: { kept: { enabled: true, transport: { type: "http", url: `http://${host}/mcp`, headers: [{ name: "X-Mine", value: s("mcp"), sensitive: true }], oauth: { clientId: "c", clientSecret: { value: s("mcpclient"), sensitive: true } } } } } } }],
  };
};

/** `input` with each field that holds no secret wrong in turn, and left out. */
function* wrong(input, path = []) {
  const at = path.reduce((it, key) => it[key], input);
  for (const key of Object.keys(at)) {
    const value = at[key];
    if (value !== null && typeof value === "object") yield* wrong(input, [...path, key]);
    if (JSON.stringify(value).includes("Zanzibar") && typeof value === "string") continue;
    for (const other of [5, null, "no such thing", undefined, {}]) {
      if (JSON.stringify(value).includes("Zanzibar")) continue;
      const copy = structuredClone(input);
      const parent = path.reduce((it, one) => it[one], copy);
      if (other === undefined) {
        if (Array.isArray(parent)) parent.splice(key, 1);
        else delete parent[key];
      } else parent[key] = other;
      yield copy;
    }
  }
}

function* files(folder) {
  for (const entry of readdirSync(folder, { withFileTypes: true })) {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) yield* files(path);
    else if (entry.isFile() && statSync(path).size < 200_000_000) yield path;
  }
}

export default {
  title: "secrets typed into forms that are refused",
  priority: 3,
  async run(t) {
    const folder = dirname(t.project);
    let sent = 0;
    const host = createServer((request, response) => {
      sent += 1;
      let body = "";
      request.on("data", (part) => (body += part));
      request.on("end", () => {
        const text = `cannot serve ${request.url} ${JSON.stringify(request.headers)} ${body}`;
        if (request.url.includes("git")) response.writeHead(401, { "www-authenticate": "Basic" }).end(text);
        else response.writeHead(500, { "content-type": "application/json" }).end(JSON.stringify({ error: text, message: text }));
      });
    });
    host.listen(0, "127.0.0.1");
    await once(host, "listening");
    writeFileSync(join(folder, "bin", "git"), `#!/bin/sh\necho "$*" >> '${join(folder, "git.args")}'\nexec /usr/bin/git "$@"\n`);
    chmodSync(join(folder, "bin", "git"), 0o755);
    await t.connect();
    const projectId = await createProject(t);
    const threadId = await createThread(t, projectId);
    const answers = {};
    const told = {};
    let calls = 0;
    const ask = async (name, method, input) => {
      calls += 1;
      const answer = await t.call(name, method, input, { recorded: false, timeoutMs: 15_000 }).catch((error) => ({ thrown: `${error}` }));
      const text = JSON.stringify(answer);
      if (/Zanzibar/.test(text)) told[`${name} ${method}`] = text.slice(0, 400);
      return text.slice(0, 300);
    };
    for (const [name, [method, given]] of Object.entries(inputs(`127.0.0.1:${host.address().port}`, threadId, folder))) {
      const input = JSON.parse(JSON.stringify(given).replaceAll("PROJECT", projectId).replaceAll('"MODEL"', JSON.stringify(t.model)));
      answers[name] = [await ask(name, method, input)];
      for (const one of wrong(input)) answers[name].push(await ask(name, method, one));
    }
    await ask("read back", "server.getSettings", {});
    await ask("read back", "server.getConfig", {});
    await ask("servers", "mcpGateway.servers", {});
    await ask("sign in", "mcpGateway.signIn.start", { serverName: "kept" });
    await ask("models", "server.listTextGeneratorModels", { id: "g" });
    await ask("traces", "server.getTraceDiagnostics", {});
    // The settings kept the host's addresses, whose port differs from side to side.
    await ask("forget the addresses", "server.updateSettings", { patch: { mcpServers: { kept: null }, textGenerators: { g: null }, usageLimitSources: { u: null }, observability: { otlpTracesUrl: "" } } });
    await t.settle(6000);
    host.close();
    const kept = {};
    for (const path of files(folder)) {
      const text = readFileSync(path, "latin1");
      const found = [...new Set(text.match(/Zanzibar[a-z]+Umbrella/g) ?? [])].sort();
      if (found.length) kept[relative(folder, path)] = found;
    }
    writeFileSync(join(folder, "planted.json"), JSON.stringify({ calls, sent, kept, told, answers }, null, 1));
    for (const row of t.database("SELECT webhook_token FROM scheduled_tasks")) t.record("a task's address", { secret: row.webhook_token });
    t.record("where secrets are", { kept: Object.keys(kept).filter((it) => /log|trace|args/.test(it)), told: Object.keys(told) });
  },
};

// Records upstream's answers, on a server with nothing in it, to every method
// talia-placeholders answers for. Started by record.sh.
//
// Payloads are the ones the web app sends, without the flags that only change
// the form of an answer (compact rows), so a static answer is upstream's own
// answer to a client that did not ask for them.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { withUpstream } from "../../../talia-web/tests/upstream/upstream.mjs";

const expected = join(dirname(fileURLToPath(import.meta.url)), "expected");
mkdirSync(expected, { recursive: true });

const calls = {
  "server.reportClientActivity": {
    environmentId: "environment",
    clientId: "client",
    clientKind: "web",
    visible: true,
    focused: true,
    recentlyInteracted: true,
    appState: "active",
    scopes: [],
    ttlMs: 120000,
    observedAt: "2026-01-02T03:04:05.000Z",
  },
  "server.refreshProviders": { omitProviders: true },
  "server.getSettings": {},
  "server.getProviderRuntimeModeLimits": { instanceId: "codex", cwd: "/usr/share" },
  "preview.reportProfiles": { profiles: [], defaultProfileId: "default", recordingFrameRate: 30 },
  "preview.list": { threadId: "thread:none" },
  "issueTrackers.list": {},
  "issues.list": { state: "open", involvement: "all", limit: 50 },
  "peerLinks.list": {},
  "peerLinks.names": {},
  "mcpGateway.servers": {},
  "tools.agentMcpServers": {},
  "orchestration.getArchivedShellSnapshot": {},
  "orchestration.getOlderSettledThreads": {
    before: { settledAt: "2026-01-02T03:04:05.000Z" },
    limit: 0,
  },
  "orchestration.getThreadTitles": { threadIds: ["thread:none"] },
  // The recorder's home has no sign-in.
  "sourceControl.starred": { provider: "github", host: "github.com", repository: "owner/name" },
};

const streams = {
  "orchestration.subscribeShell": { requestCompletionMarker: true },
  subscribeAuthAccess: {},
  subscribeProjectClones: {},
  "orchestration.subscribePromptSuggestion": { threadId: "thread:none" },
  subscribeDiscoveredLocalServers: {},
};
// The answer depends on the agent asked about.
const agents = ["claudeAgent", "codex", "antigravity"];
const agentStreams = ["provider.install.subscribe", "provider.auth.subscribe"];
// A second account of an agent, which the settings page asks about as well.
const SECOND = { claude_work: { driver: "claudeAgent", displayName: "Work" } };

const second = await withUpstream(
  async ({ connect, scrub }) => {
    const client = await connect();
    const found = {};
    for (const tag of agentStreams) {
      const payload = { instanceId: "claude_work" };
      found[tag] = scrub({ payload, ...(await client.stream(tag, payload)) });
    }
    return found;
  },
  { settings: { enableProviderUpdateChecks: false, providerInstances: SECOND } },
);

await withUpstream(async ({ connect, scrub, sandbox }) => {
  const client = await connect();
  const answers = { calls: {}, streams: {}, agentStreams: {} };
  for (const [tag, payload] of Object.entries(calls)) {
    answers.calls[tag] = { payload, exit: await client.call(tag, payload) };
  }
  for (const [tag, payload] of Object.entries(streams)) {
    answers.streams[tag] = { payload, ...(await client.stream(tag, payload)) };
  }
  for (const tag of agentStreams) {
    answers.agentStreams[tag] = [];
    for (const instanceId of agents) {
      const payload = { instanceId };
      answers.agentStreams[tag].push({ payload, ...(await client.stream(tag, payload)) });
    }
    answers.agentStreams[tag].push(second[tag]);
  }
  // Last, as the answers before are those without a project.
  const projectId = "project:recorded";
  await client.call("projects.mutate", {
    type: "project.create",
    commandId: "command:recorded",
    projectId,
    title: "project",
    workspaceRoot: sandbox.dirs.project,
    createWorkspaceRootIfMissing: true,
    defaultModelSelection: null,
  });
  for (const [tag, payload] of [
    ["workspace.taskFolder", { worktreePath: "/nowhere" }],
    ["workspace.layoutCommands", { projectId }],
  ]) {
    answers.calls[tag] = { payload, exit: await client.call(tag, payload) };
  }
  // Whatever runs on the recording machine stays out of the recording.
  for (const item of answers.streams.subscribeDiscoveredLocalServers.items) item.servers = [];
  writeFileSync(join(expected, "answers.json"), `${JSON.stringify(scrub(answers), null, 1)}\n`);
});

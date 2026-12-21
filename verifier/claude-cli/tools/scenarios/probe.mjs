// The capability probe (apps/server/src/provider/ClaudeProvider.ts): a query
// whose prompt never yields, used only for its initialize response and two
// control requests. No request reaches the API.
import { run, sdk, baseEnvironment, sleep } from "../lib.mjs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

await run("probe", async ({ dir, cwd, log }) => {
  const never = (async function* () {
    await new Promise(() => {});
  })();
  const abortController = new AbortController();
  const options = {
    persistSession: false,
    settings: { disableAllHooks: true },
    allowedTools: [],
    mcpServers: {},
    strictMcpConfig: true,
    settingSources: ["user", "project", "local"],
    abortController,
    pathToClaudeCodeExecutable: resolve(dirname(fileURLToPath(import.meta.url)), "../record-claude"),
    cwd,
    stderr: () => {},
    env: {
      ...baseEnvironment(),
      ENABLE_CLAUDEAI_MCP_SERVERS: "false",
      CLAUDE_CODE_AUTO_CONNECT_IDE: "0",
      CLAUDE_WIRE_DIR: dir,
    },
  };
  log({ kind: "call", name: "query.open (probe)", args: [{ ...options, env: "<see launch file>", abortController: "<AbortController>" }] });
  const query = sdk.query({ prompt: never, options });
  const init = await query.initializationResult();
  log({ kind: "return", name: "query.initializationResult", value: init });
  const usage = await query.usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET({ skipBehaviors: true }).catch((error) => ({ error: String(error) }));
  log({ kind: "return", name: "query.usage", value: usage });
  const settings = await query.getSettings().catch((error) => ({ error: String(error) }));
  log({ kind: "return", name: "query.getSettings", value: settings });
  abortController.abort();
  await sleep(4000);
});

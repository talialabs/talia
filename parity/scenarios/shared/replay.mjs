/**
 * What a scenario needs whose threads run on upstream's own replay agent ("Replay
 * (dev)", `apps/server/scripts/dev-replay-agent.ts`), an ACP agent added by a
 * command of its own. Each of its "models" is a recorded conversation.
 */
import { join } from "node:path";

import { UPSTREAM } from "../../lib/upstream.mjs";

export const replay = {
  settings: {
    providerInstances: {
      devReplay: {
        driver: "acpRegistry",
        displayName: "Replay (dev)",
        // Short waits, but not none: what a server makes of a stream depends on it.
        environment: [{ name: "T3_DEV_REPLAY_MAX_DELAY_MS", value: "40", sensitive: false }],
        config: {
          source: "local",
          commandPath: process.execPath,
          commandArgs: [join(UPSTREAM, "apps/server/scripts/dev-replay-agent.ts")],
        },
      },
    },
  },
  model: { instanceId: "devReplay", model: "showcase" },
};

/** The selection of one of the agent's recorded conversations. */
export const played = (model) => ({ modelSelection: { instanceId: "devReplay", model } });

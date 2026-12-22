// Upstream's scenario config with one change that matters: the app under test is one server with
// the built web app (`scenarios-talia/app.ts`) instead of the dev server and Vite. Which server
// comes from the environment (`TALIA_SCN_SERVER`).
import { web } from "@e2e-dev/web";
import type { E2EConfig } from "e2e";

import base, { T3_HOME } from "./e2e.config.ts";

const [upstreamWeb] = base.targets;
const app = upstreamWeb!.app;
const passedOn = ["TALIA_SCN_SERVER", "TALIA_SCN_BINARY", "TALIA_SCN_WEB"];

export default {
  ...base,
  targets: [
    {
      name: "web",
      // A fixed language and time zone, so that two runs draw the same words.
      engine: web({
        viewport: { width: 1280, height: 800 },
        locale: "en-US",
        timezoneId: "UTC",
      }),
      app: {
        ...app,
        command: {
          ...app.command,
          args: [
            new URL("scenarios-talia/app.ts", import.meta.url).pathname,
            T3_HOME,
            "{port}",
          ],
          inheritEnv: [...app.command.inheritEnv, ...passedOn],
          log: process.env.TALIA_SCN_APP_LOG ?? app.command.log,
        },
      },
    },
  ],
  video: "off",
  trace: "retain-on-failure",
  reporters: ["list"],
} satisfies E2EConfig;

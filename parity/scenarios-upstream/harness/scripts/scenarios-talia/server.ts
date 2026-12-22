// Starts the server under test on a home of its own. Upstream's `start-app.ts` starts the dev
// server and Vite; here one server serves the built web app, so both servers are drawn by the
// same bundle and their pictures can be compared.
import { writeFileSync, readFileSync } from "node:fs";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Effect from "effect/Effect";
import { spawn, type ChildProcess } from "node:child_process";
import { join } from "node:path";

import { prepareHome, SCENARIO_MACHINE_ENV } from "../scenarios/start-app.ts";

export type Server =
  | { readonly kind: "upstream" }
  | { readonly kind: "talia"; readonly binary: string; readonly web: string };

/** What the runner says in the environment: which server, and for talia its program and web app. */
export function serverFromEnvironment(env: NodeJS.ProcessEnv): Server {
  if (env.TALIA_SCN_SERVER !== "talia") return { kind: "upstream" };
  const binary = env.TALIA_SCN_BINARY;
  const web = env.TALIA_SCN_WEB;
  if (!binary || !web) throw new Error("TALIA_SCN_BINARY and TALIA_SCN_WEB are not set");
  return { kind: "talia", binary, web };
}

/**
 * A fresh home as upstream's scenarios make it, plus the replay agent. Upstream's server writes
 * that entry itself only when it runs beside a dev server.
 */
export async function prepare(home: string, checkout: string) {
  await Effect.runPromise(prepareHome(home).pipe(Effect.provide(NodeServices.layer)));
  const file = join(home, "userdata", "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.providerInstances.devReplay = {
    displayName: "Replay (dev)",
    driver: "acpRegistry",
    config: {
      source: "local",
      commandPath: process.execPath,
      commandArgs: [join(checkout, "apps/server/scripts/dev-replay-agent.ts")],
    },
  };
  // talia does not read T3CODE_ENVIRONMENT_LABEL, which names upstream's server in a scenario.
  // Its `environmentName` setting does the same, and scenarios look the machine up by that name.
  if (process.env.TALIA_SCN_SERVER === "talia") {
    settings.environmentName = SCENARIO_MACHINE_ENV.T3CODE_ENVIRONMENT_LABEL;
  }
  writeFileSync(file, JSON.stringify(settings));
}

export function serve(input: {
  readonly server: Server;
  readonly checkout: string;
  readonly home: string;
  readonly port: string;
  /** Upstream only: admits the origin of another machine's web app. */
  readonly devUrl?: string;
  readonly stdout: "inherit" | "pipe";
}): ChildProcess {
  const { server, checkout, home, port, devUrl } = input;
  const args = ["serve", "--host", "127.0.0.1", "--port", port, "--base-dir", home];
  const [command, commandArgs] =
    server.kind === "upstream"
      ? [
          process.execPath,
          ["apps/server/src/bin.ts", ...args, ...(devUrl ? ["--dev-url", devUrl] : [])],
        ]
      : [server.binary, [...args, "--static-dir", server.web]];
  return spawn(command, commandArgs, {
    cwd: checkout,
    env: {
      ...process.env,
      PATH: `${join(home, "bin")}:${process.env.PATH ?? ""}`,
      T3CODE_AUTO_BOOTSTRAP_PROJECT_FROM_CWD: "0",
      ...SCENARIO_MACHINE_ENV,
    },
    stdio: ["ignore", input.stdout, "inherit"],
  });
}

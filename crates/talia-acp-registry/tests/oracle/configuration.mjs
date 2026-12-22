// Writes tests/fixtures/configuration.json: what upstream makes of the cases.
import * as fs from "node:fs";
import { commands, methods, sessions, spawn } from "./cases.mjs";
import { crate, load } from "./upstream.mjs";

const probe = await load("packages/provider-acp-registry/src/server/probe.ts");
const { parseSessionModeState } = await load("packages/provider-acp/src/server/sessionConfig.ts");

const map = (cases, run) =>
  Object.entries(cases).map(([name, input]) => ({ name, input, expected: run(input) }));

fs.mkdirSync(`${crate}tests/fixtures`, { recursive: true });
fs.writeFileSync(
  `${crate}tests/fixtures/configuration.json`,
  `${JSON.stringify(
    {
      sessions: map(sessions, (answer) =>
        probe.normalizeAcpRegistryLiveConfiguration(
          answer.configOptions ?? [],
          parseSessionModeState(answer),
          answer.models,
        ),
      ),
      commands: map(commands, probe.normalizeAcpRegistryCommands),
      spawn,
      methods: map(methods, (list) => probe.normalizeAcpRegistryAuthMethods(list, spawn)),
    },
    null,
    2,
  )}\n`,
);

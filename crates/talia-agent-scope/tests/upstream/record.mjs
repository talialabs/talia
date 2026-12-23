// Runs scenarios.json with upstream's own agentScope.ts and writes down every
// answer and every call of the two programs. record.sh feeds this file to Node
// on stdin from upstream's server package.
//
// The names of units and slices are written as talia has them. Random ids
// become numbers, in the order in which they appear.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";

import * as ServerConfig from "./src/config.ts";
import * as ProcessRunner from "./src/processRunner.ts";
import { make, ownedAgentSlice } from "./src/process/agentScope.ts";
import * as ProviderProcesses from "./src/process/providerProcesses.ts";

const [here, out, tmp] = process.argv.slice(2);
const scenarios = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "scenarios.json"), "utf8"));
const script = NodeFS.readFileSync(NodePath.join(here, "../../src/scripted.sh"), "utf8");
/** Longer than the calls that go on after an answer need. */
const QUIET_MS = 400;

const runScenario = (scenario, dir) =>
  Effect.gen(function* () {
    const bin = NodePath.join(dir, "bin");
    const groups = NodePath.join(dir, "cgroup");
    for (const folder of [bin, groups, NodePath.join(dir, "units"), NodePath.join(dir, "fail")]) {
      NodeFS.mkdirSync(folder, { recursive: true });
    }
    for (const name of ["systemctl", "systemd-run"]) {
      const text = script.replaceAll("SELF", name).replaceAll("DIR", dir);
      NodeFS.writeFileSync(NodePath.join(bin, name), text, { mode: 0o755 });
    }
    NodeFS.writeFileSync(NodePath.join(bin, "agent"), "#!/bin/sh\n", { mode: 0o755 });
    NodeFS.writeFileSync(NodePath.join(dir, "calls"), "");
    const fail = (what) => NodeFS.writeFileSync(NodePath.join(dir, "fail", what), "");
    if (scenario.oomPolicy === false) fail("oom-policy");
    for (const what of scenario.fail ?? []) fail(what);

    const memory = { totalKb: 16777216, swapKb: 2097152 };
    const { stateDir } = yield* ServerConfig.ServerConfig;
    const owned = ownedAgentSlice(stateDir);
    const setUnit = (unit, group, state) => {
      const folder = NodePath.join(groups, group);
      NodeFS.mkdirSync(folder, { recursive: true });
      NodeFS.chmodSync(folder, 0o755);
      const file = (name, text) =>
        text === undefined
          ? NodeFS.rmSync(NodePath.join(folder, name), { force: true })
          : NodeFS.writeFileSync(NodePath.join(folder, name), text);
      file(
        "cgroup.events",
        state.populated === undefined ? undefined : `populated ${state.populated}\nfrozen 0\n`,
      );
      file(
        "memory.events",
        state.oomKills === undefined
          ? undefined
          : `low 0\noom ${state.oomKills}\noom_kill ${state.oomKills}\noom_group_kill 0\n`,
      );
      file("cgroup.kill", state.killFile === false ? undefined : "");
      // Upstream would create the file; the kernel lets nobody do that.
      if (state.killFile === false) NodeFS.chmodSync(folder, 0o555);
      NodeFS.writeFileSync(
        NodePath.join(dir, "units", unit),
        `LoadState=loaded\nActiveState=${state.activeState ?? "active"}\n` +
          `Result=${state.result ?? "success"}\nOOMPolicy=${state.oomPolicy ?? "stop"}\n` +
          `ControlGroup=${group}\n`,
      );
    };
    if (scenario.leftovers) setUnit(owned, `/${owned}`, scenario);

    const ids = new Map();
    const plain = (value) =>
      JSON.parse(
        JSON.stringify(value ?? null)
          .replaceAll(NodePath.relative(process.cwd(), bin), "<relative>")
          .replaceAll(process.cwd(), "<cwd>")
          .replaceAll(bin, "<bin>")
          .replaceAll(owned, "app-talia-agents-<owned>.slice")
          .replaceAll("app-t3code", "app-talia")
          .replaceAll('"t3-agent"', '"talia-agent"')
          .replace(/t3code-([a-z-]+)-([0-9a-f]{8})\.scope/g, (_, name, id) => {
            if (!ids.has(id)) ids.set(id, ids.size + 1);
            return `talia-${name}-<${ids.get(id)}>.scope`;
          }),
      );
    let seen = 0;
    const calls = () => {
      const text = NodeFS.readFileSync(NodePath.join(dir, "calls"), "utf8");
      const all = text.split("\n").slice(0, -1);
      const fresh = all.slice(seen);
      seen = all.length;
      return plain(fresh.map((line) => line.split("\t")));
    };

    const fileSystem = yield* FileSystem.FileSystem;
    const inside = (path) => path.replace("/sys/fs/cgroup", groups);
    const scope = yield* make.pipe(
      Effect.provideService(ProviderProcesses.ProviderProcesses, {
        hasOtherLiveOwner: scenario.liveOwner === true,
      }),
      Effect.provideService(HostProcess.Platform, "linux"),
      Effect.provideService(HostProcess.TotalMemoryBytes, () => memory.totalKb * 1024),
      Effect.provideService(HostProcess.Environment, { PATH: bin, XDG_RUNTIME_DIR: "/run/user/1" }),
      Effect.provideService(FileSystem.FileSystem, {
        ...fileSystem,
        readFileString: (path, encoding) =>
          path === "/proc/meminfo"
            ? Effect.sync(
                () => `MemTotal:       ${memory.totalKb} kB\nSwapTotal:      ${memory.swapKb} kB\n`,
              )
            : fileSystem.readFileString(inside(path), encoding),
        readDirectory: (path, options) => fileSystem.readDirectory(inside(path), options),
        writeFileString: (path, data, options) =>
          fileSystem.writeFileString(inside(path), data, options),
      }),
      Effect.provide(ProcessRunner.layer),
    );
    const results = [{ start: calls() }];

    const units = new Map();
    const groupOf = new Map();
    const steps = {
      wrap: ({ as, relativePath, ...input }) =>
        scope
          .wrap({
            ...input,
            env: { PATH: relativePath ? NodePath.relative(process.cwd(), bin) : bin },
          })
          .pipe(
            Effect.map(({ command, args, unit }) => {
              units.set(as, unit);
              return { command, args, unit };
            }),
          ),
      unit: ({ of, slice, inSlice, ...state }) =>
        Effect.sync(() => {
          const unit = slice ? "app-t3code-agents.slice" : units.get(of);
          const group = inSlice ? `/app-t3code-agents.slice/${owned}/${unit}` : `/${unit}`;
          groupOf.set(of, group);
          setUnit(unit, group, state);
        }),
      stop: (name) => scope.stop(units.get(name) ?? name),
      kill: (thread) =>
        scope.kill(thread).pipe(
          Effect.map((killed) => ({
            killed,
            written: [...groupOf.values()].map((group) => {
              const file = NodePath.join(groups, group, "cgroup.kill");
              if (!NodeFS.existsSync(file)) return null;
              const text = NodeFS.readFileSync(file, "utf8");
              NodeFS.writeFileSync(file, "");
              return text;
            }),
          })),
        ),
      oomKilled: (thread) => scope.oomKilled(thread),
      clear: (thread) => scope.clear(thread),
      groups: () =>
        scope.controlGroups.pipe(
          Effect.map(
            (found) =>
              found && {
                ...found,
                scopes: found.scopes.toSorted((a, b) => a.agent.localeCompare(b.agent)),
              },
          ),
        ),
      memory: (now) => Effect.sync(() => void Object.assign(memory, now)),
      fail: (what) => Effect.sync(() => fail(what)),
      works: (what) => Effect.sync(() => NodeFS.rmSync(NodePath.join(dir, "fail", what))),
      settle: (millis) => Effect.sleep(millis - QUIET_MS),
    };
    for (const step of scenario.steps) {
      const [[kind, input]] = Object.entries(step);
      const answer = plain(yield* steps[kind](input));
      yield* Effect.sleep(QUIET_MS);
      results.push({ [kind]: answer, calls: calls() });
    }
    return results;
  }).pipe(
    Effect.scoped,
    Effect.provide(
      ServerConfig.layerTest(process.cwd(), { prefix: "agent-scope-" }).pipe(
        Layer.provideMerge(NodeServices.layer),
      ),
    ),
    Effect.provide(Logger.layer([])),
  );

const expected = {};
for (const [at, [name, scenario]] of Object.entries(scenarios).entries()) {
  expected[name] = await Effect.runPromise(runScenario(scenario, NodePath.join(tmp, `case-${at}`)));
}
expected["owned slices"] = Object.fromEntries(
  ["", "/home/someone/.talia/userdata", "/tmp/ünï"].map((stateDir) => [
    stateDir,
    ownedAgentSlice(stateDir).replace("app-t3code", "app-talia"),
  ]),
);
NodeFS.writeFileSync(out, `${JSON.stringify(expected, null, 1)}\n`);

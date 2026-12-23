// What upstream's `NativeAppIconResolver` asks macOS and answers, for the cases
// of app-icons-cases.json, with the programs stood in for. Run by record.sh, on
// stdin, in upstream's apps/server:
//
//   node --input-type=module - <cases.json> <out.json> < app-icons.mjs
import { createHash } from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { ChildProcessSpawner } from "effect/process";

import * as NativeAppIconResolver from "./src/assets/NativeAppIconResolver.ts";
import * as ServerConfig from "./src/config.ts";

const [casesPath, out] = process.argv.slice(2);
const cases = JSON.parse(NodeFS.readFileSync(casesPath, "utf8"));

const recorded = [];
for (const one of cases) {
  const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "icons-")));
  const at = (text) => text.replaceAll("$ROOT", root);
  const named = (text) => text.replaceAll(root, "$ROOT");
  for (const [file, content] of Object.entries(one.files)) {
    const path = NodePath.join(root, file);
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.writeFileSync(path, content);
  }
  for (const [link, target] of Object.entries(one.links ?? {})) {
    const path = NodePath.join(root, link);
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.symlinkSync(at(target), path);
  }

  let commands = [];
  const answer = ({ command, args }) => {
    const program = NodePath.basename(command);
    const shown = program === "sips" ? [...args.slice(0, -1), "$TMP"] : args;
    commands.push([program, ...shown.map(named)]);
    if (program === "plutil") return `${one.plist[args[1]] ?? ""}\n`;
    if (program === "mdfind") return (one.mdfind ?? []).map((line) => `${at(line)}\r\n`).join("");
    if (program === "mdls") return one.mdls?.[named(args.at(-1))] ?? "(null)";
    if (one.sips !== "nothing") NodeFS.writeFileSync(args.at(-1), "png");
    return "";
  };
  const spawner = {
    string: (command) =>
      command.command.endsWith("mdfind") && one.mdfind === null
        ? Effect.suspend(() => {
            answer(command);
            return Effect.fail(new Error("no search"));
          })
        : Effect.sync(() => answer(command)),
  };

  const app = JSON.parse(at(JSON.stringify(one.app)));
  const cache = NodePath.join(root, "caches");
  const asks = await Effect.gen(function* () {
    const resolver = yield* NativeAppIconResolver.make;
    const asks = [];
    for (let ask = 0; ask < (one.asks ?? 1); ask += 1) {
      commands = [];
      const icon = yield* resolver.resolve(app);
      asks.push({ icon: icon !== null, commands });
      if (icon !== null) {
        const sips = asks.flatMap((made) => made.commands).find(([name]) => name === "sips");
        const source = at(sips[sips.length - 3] ?? "");
        const version = one.plist.CFBundleVersion || one.plist.CFBundleShortVersionString || "";
        const bundle = source.slice(0, source.indexOf(".app/") + 4);
        const key = createHash("sha256").update(`${bundle}\0${version}\0${source}`).digest("hex");
        const wanted = NodePath.join(cache, "native-app-icons", `${key}-128.png`);
        if (icon !== wanted) throw new Error(`${one.name}: cached as ${icon}, not ${wanted}`);
        Object.assign(asks[asks.length - 1], { source: named(source), version });
        if (one.forget) NodeFS.rmSync(icon);
      }
    }
    return asks;
  }).pipe(
    Effect.provide(
      Layer.mergeAll(
        Layer.succeed(ChildProcessSpawner.ChildProcessSpawner, spawner),
        Layer.succeed(HostProcess.Platform, one.platform ?? "darwin"),
        Layer.succeed(HostProcess.HomeDirectory, NodePath.join(root, "home")),
        Layer.succeed(ServerConfig.ServerConfig, { providerStatusCacheDir: cache }),
      ),
    ),
    Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    Effect.runPromise,
  );
  NodeFS.rmSync(root, { recursive: true, force: true });
  recorded.push({ name: one.name, asks });
}
NodeFS.writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);

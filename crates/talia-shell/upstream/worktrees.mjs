// Records which threads upstream finds in a worktree, with folders and links on
// disk. `$DIR` stands for the temporary folder they are in.
//
//   . scripts/upstream-env.sh
//   node crates/talia-shell/upstream/worktrees.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { Effect, load, run } from "./lib.mjs";

const TaskFolders = await load("src/workspace/TaskFolders.ts");
const NodeServices = await load("node_modules/@effect/platform-node/dist/NodeServices.js");

const directory = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-worktrees-")));
const folders = ["feature", "feature/inside", "feature-two", "Feature"];
const links = { "feature-alias": "feature", "inside-alias": "feature/inside" };
// What the threads have stored, one path per thread.
const stored = [
  "$DIR/feature",
  "$DIR/feature/",
  "$DIR/feature/inside",
  "$DIR/feature/gone",
  "$DIR/feature-two",
  "$DIR/Feature",
  "$DIR/feature-alias",
  "$DIR/inside-alias",
  "$DIR/feature-alias/gone",
  "$DIR/feature/../feature-two",
  " $DIR/feature ",
  "C:\\work\\Feature",
  "c:/work/feature/inside/",
  "\\\\host\\share\\feature",
  "//host/share/feature",
];
const asked = [
  "$DIR/feature",
  "$DIR/feature/",
  "$DIR/feature-alias",
  "$DIR/feature/inside",
  "$DIR/feature/gone",
  "$DIR/feature-two",
  "$DIR/none",
  "$DIR",
  "/",
  "C:/WORK/feature",
  "C:\\",
  "\\\\HOST/share",
  "//host/share",
];

try {
  for (const folder of folders) NodeFS.mkdirSync(NodePath.join(directory, folder), { recursive: true });
  for (const [link, target] of Object.entries(links)) {
    NodeFS.symlinkSync(NodePath.join(directory, target), NodePath.join(directory, link));
  }
  const real = (path) => path.replace("$DIR", directory);
  const bindings = stored.map((path, index) => ({ threadId: index, worktreePath: real(path) }));
  const cases = [];
  for (const path of asked) {
    const found = await run(
      TaskFolders.findWorktreeThreadIds(bindings, real(path)).pipe(Effect.provide(NodeServices.layer)),
    );
    cases.push({ asked: path, found });
  }
  NodeFS.writeFileSync(
    NodePath.join(import.meta.dirname, "../tests/fixtures/worktrees.json"),
    `${JSON.stringify({ folders, links, stored, cases }, null, 1)}\n`,
  );
} finally {
  NodeFS.rmSync(directory, { recursive: true, force: true });
}

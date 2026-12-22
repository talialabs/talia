// Which made-up project updates upstream's `ProjectMutation` schema takes.
//
//   . scripts/upstream-env.sh
//   node crates/talia-projects/upstream/make-input-fixtures.mjs
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeURL from "node:url";
import { load } from "./lib.mjs";

const need = NodeModule.createRequire(`${process.env.TALIA_UPSTREAM}/packages/contracts/package.json`);
const Schema = await import(NodeURL.pathToFileURL(need.resolve("effect/Schema")).href);
const Exit = await import(NodeURL.pathToFileURL(need.resolve("effect/Exit")).href);
const { ProjectMutation } = await load("../../packages/contracts/src/project.ts");

const lucide = (name) => ({ projectIcon: { kind: "lucide", name, color: "blue" } });
const emoji = (value) => ({ projectIcon: { kind: "emoji", emoji: value } });
const monogram = (text) => ({ projectIcon: { kind: "monogram", text, color: "blue" } });
const folders = (key, count, name = "n") => ({
  [key]: Array.from({ length: count }, (_, at) => ({ path: `/f/${at}`, name })),
});

const updates = [
  {},
  { projectIcon: null },
  lucide("folder"),
  lucide(" folder-open "),
  lucide("Folder"),
  lucide("a--b"),
  lucide("-a"),
  lucide("a".repeat(64)),
  lucide("a".repeat(65)),
  emoji("😀"),
  emoji("x".repeat(32)),
  emoji("x".repeat(33)),
  emoji("😀".repeat(16)),
  emoji("😀".repeat(17)),
  monogram("ab"),
  monogram(" ab "),
  monogram("A1"),
  monogram("é"),
  monogram("e\u0301"),
  monogram("क्ष"),
  monogram("a\u200d"),
  monogram("\u0301a"),
  monogram("a b"),
  monogram("a!"),
  monogram("a_b"),
  monogram("😀"),
  monogram("Ⅻ"),
  monogram("a".repeat(32)),
  monogram("a".repeat(33)),
  monogram("𝔸".repeat(16)),
  monogram("𝔸".repeat(17)),
  folders("trackedFolders", 128),
  folders("trackedFolders", 129),
  folders("trackFolders", 129),
  folders("trackFolders", 1, "n".repeat(128)),
  folders("trackFolders", 1, "n".repeat(129)),
];

const cases = updates.map((fields) => {
  const input = { type: "project.update", commandId: "c", projectId: "p", ...fields };
  return { input, taken: Exit.isSuccess(Schema.decodeUnknownExit(ProjectMutation)(input)) };
});
NodeFS.writeFileSync(
  new URL("../tests/fixtures/input.json", import.meta.url),
  `[\n${cases.map((each) => JSON.stringify(each)).join(",\n")}\n]\n`,
);
console.log(cases.length, "cases,", cases.filter((each) => each.taken).length, "taken");

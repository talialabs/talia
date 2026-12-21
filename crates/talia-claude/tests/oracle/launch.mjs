// Records what upstream reads from the launch arguments, into
// tests/fixtures/launch.json. Paths below the case's directory are written as
// `<dir>`, so that the test can use a directory of its own.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { adapters, bare, crate, exposing, load } from "./upstream.mjs";

exposing(`${adapters}/ClaudeAdapter.ts`, ["readClaudeAppendSystemPromptFile"]);
const { parseCliArgs, tokenizeCliArgs } = await load("packages/shared/src/cliArgs.ts");
const skills = await load("apps/server/src/provider/Drivers/ClaudeSkills.ts");
const { readClaudeLaunchArgSettings } = await load(`${adapters}/ClaudeAdapterSupport.ts`);
const { readClaudeAppendSystemPromptFile } = await load(`${adapters}/ClaudeAdapter.ts`);
const HostProcess = await bare("@t3tools/shared/HostProcess");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const Effect = await bare("effect/Effect");
const FileSystem = await bare("effect/FileSystem");
const Path = await bare("effect/Path");

const words = [
  "",
  "   ",
  "--chrome",
  "--model opus --verbose",
  "--model=opus --model sonnet",
  "--a= --b '' --c",
  "stray --flag value stray2 --other",
  "--one -- --two three",
  "--append-system-prompt --be-brief --x y",
  "--append-system-prompt",
  "--append-system-prompt ''",
  "--append-system-prompt=--x",
  `--append-system-prompt "a \\"quoted\\" \\$x \\n b" --y`,
  `--p 'single \\' --q a\\ b c\\d "un closed`,
  `--p a"b c"d'e f'g --tail\\`,
  "--tab\tvalue\nnext --line\r\nvalue\u000b--vt\u000c--ff",
  "--nb\u00a0sp a\\\u00a0b \\'q\\'",
  "--unicode h\u00e9llo\ud83d\ude00 --=x --",
  "--add-dir a b --add-dir=c d --add-dir e -v f --add-dir",
  "--add-dir 'a b' -- --add-dir c",
  "--plugin-dir a --plugin-dir=b --plugin-dir --plugin-dir c d",
  "--append-system-prompt --plugin-dir x --plugin-dir y",
  "--name --plugin-dir z --other --plugin-dir -- w",
  "--plugin-dir= --plugin-dir ''",
  "-p short --plugin-dir -x",
];

const files = {
  "work/settings.json": '{"model":"opus","env":{"A":"1"}}',
  "work/lenient.json": '\ufeff{\n// note\n"a": [1,2,],\n"url": "http://x//y", /* c */ "b": {"c": null,},}',
  "work/array.json": "[1]",
  "work/broken.json": '{"a":',
  "work/empty.json": "",
  "work/append.txt": "Be brief.\n\n",
  "home/settings.json": '{"home":true}',
  "home/append.txt": "From home.",
};
const reads = [
  "",
  "--settings",
  "--settings ''",
  "--settings '   '",
  `--settings '{"fastMode":true,"n":1.50}'`,
  `--settings ' {"a":1,} '`,
  `--settings '{"a":'`,
  `--settings '{"a":1} x'`,
  "--settings settings.json",
  "--settings ./sub/../settings.json",
  "--settings lenient.json",
  "--settings array.json",
  "--settings broken.json",
  "--settings empty.json",
  "--settings missing.json",
  "--settings ~/settings.json",
  "--settings ~",
  "--settings ~other/settings.json",
  "--settings settings.json --settings broken.json",
  "--append-system-prompt",
  "--append-system-prompt ''",
  "--append-system-prompt-file",
  "--append-system-prompt-file=",
  "--append-system-prompt-file append.txt",
  "--append-system-prompt-file ~/append.txt --append-system-prompt Hi",
  "--append-system-prompt-file empty.json",
  "--append-system-prompt-file nowhere/append.txt",
];

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "talia-launch-"));
const written = (value) => JSON.parse(JSON.stringify(value ?? null).replaceAll(dir, "<dir>"));
try {
  for (const [name, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    fs.writeFileSync(path.join(dir, name), text);
  }
  const read = (reader, launchArgs) =>
    Effect.runPromise(
      Effect.gen(function* () {
        return yield* reader({
          settings: { launchArgs },
          cwd: path.join(dir, "work"),
          fileSystem: yield* FileSystem.FileSystem,
          path: yield* Path.Path,
        });
      }).pipe(
        Effect.match({
          onSuccess: (value) => ({ value: written(value) }),
          onFailure: (error) => ({ error: written(error.message) }),
        }),
        Effect.provideService(HostProcess.HomeDirectory, path.join(dir, "home")),
        Effect.provide(NodeServices.layer),
      ),
    );
  const fixture = {
    words: words.map((launchArgs) => ({
      launchArgs,
      tokens: tokenizeCliArgs(launchArgs),
      flags: Object.entries(parseCliArgs(launchArgs, skills.claudeLaunchArgParseOptions).flags),
      directories: skills.claudeLaunchArgDirectories(launchArgs),
      pluginDirectories: skills.claudeLaunchArgPluginDirectories(launchArgs),
    })),
    files,
    reads: [],
  };
  for (const launchArgs of reads) {
    fixture.reads.push({
      launchArgs,
      settings: await read(readClaudeLaunchArgSettings, launchArgs),
      append: await read(readClaudeAppendSystemPromptFile, launchArgs),
    });
  }
  fs.writeFileSync(`${crate}tests/fixtures/launch.json`, `${JSON.stringify(fixture, null, 2)}\n`);
} finally {
  fs.rmSync(dir, { recursive: true });
}

// Writes expected/composer_tokens.json: the files and skills the web app's message field draws as
// chips in some words, by its own `collectComposerInlineTokens` (without formulas, which it asks a
// Markdown parser for). Needs `. scripts/upstream-env.sh`, then `node composer_tokens.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });

const TEXTS = [
  "see [signal.rs](src/signal.rs) now",
  "see [signal.rs](src/signal.rs)",
  "**[app.ts](src/app.ts)** and ([b.rs](./b.rs)). Thanks",
  "see[a.md](a.md) not a link, [other](src/app.ts) keeps its words",
  "[site.com](https://site.com) [d](mailto:d) [e](//host/e) end",
  "[my file.ts](dir/my%20file.ts) [b&#91;2&#93;.ts](b%5B2%5D.ts) end",
  "[src](src/) and [x.ts](x\\y\\x.ts) end",
  "look at @src/app.ts please",
  "@src/app.ts",
  "@src/app.ts, and @docs. then (@x) a@b.c @ alone ",
  '@"a folder/my file.ts" and @"q\\"uote" end',
  "@types/node is a package, @Component( is a call ",
  "wrap @a(b). and @a). end",
  "use $lamp-oil now",
  "use $lamp-oil",
  "use $lamp-oil: now",
  "use $lamp-oil. Then",
  "use $lamp-oil:",
  "**$review** and ~$fix~ and ($check) and （$check） ",
  "pay $20 or $20k or $50-100k and $2e5 ",
  "$1password $3d-model $a:b $x:: end",
  "a$no and price€ €euro-skill £gbp ",
  "$ alone, $-x, $_y and $$double ",
  "。$skill。[a.md](a.md)。",
  "😀 $skill 😀 [é.ts](%C3%A9.ts) @é end",
  "line one $first\n$second\n",
  "$a[1] $b) $c]] done",
];

const dir = mkdtempSync(join(tmpdir(), "tokens-"));
try {
  const tar = join(dir, "source.tar");
  git("archive", "-o", tar, WEB, "packages/shared/src", "packages/contracts/src");
  execFileSync("tar", ["-xf", tar, "-C", dir]);
  for (const name of ["shared", "contracts"]) {
    symlinkSync(join(upstream, `packages/${name}/node_modules`), join(dir, `packages/${name}/node_modules`));
    writeFileSync(join(dir, `packages/${name}/package.json`), '{"type":"module"}');
  }
  const local = (file) => {
    const path = join(dir, file);
    const to = (target) => relative(dirname(path), join(dir, target)).replace(/^(?!\.)/, "./");
    return readFileSync(path, "utf8")
      .replace(/"@t3tools\/contracts\/settings"/g, () => `"${to("packages/contracts/src/settings.ts")}"`)
      .replace(/"@t3tools\/contracts"/g, () => `"${to("packages/contracts/src/index.ts")}"`)
      .replace(/"@t3tools\/shared\/([\w./-]+)"/g, (_, name) => `"${to(`packages/shared/src/${name}.ts`)}"`);
  };
  const localise = (folder) => {
    for (const entry of readdirSync(join(dir, folder), { withFileTypes: true })) {
      const file = join(folder, entry.name);
      if (entry.isDirectory()) localise(file);
      else if (file.endsWith(".ts")) writeFileSync(join(dir, file), local(file));
    }
  };
  localise("packages/shared/src");

  const { collectComposerInlineTokens } = await import(join(dir, "packages/shared/src/composerInlineTokens.ts"));
  const bytes = (text, to) => Buffer.byteLength(text.slice(0, to));
  const cases = TEXTS.map((words) => ({
    words,
    tokens: collectComposerInlineTokens(words).map((token) => [
      bytes(words, token.start),
      bytes(words, token.end),
      token.type,
      token.type === "skill" ? token.value : token.value.replace(/[/\\]+$/, "").split(/[/\\]/).pop(),
    ]),
  }));
  writeFileSync(
    join(dirname(new URL(import.meta.url).pathname), "expected/composer_tokens.json"),
    `${JSON.stringify(cases)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}

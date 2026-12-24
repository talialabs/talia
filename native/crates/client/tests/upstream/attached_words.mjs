// Writes expected/attached_words.json: what the web app's own code writes into the words of a
// message for a picture or a file, what goes with the message for it, and the words without it.
// Needs `. scripts/upstream-env.sh`, then `node attached_words.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });

/** The named top-level function of a source file. */
const one = (source, name) => {
  const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0].replace(/^(export )?/, "export ");
};

const uuid = "550e8400-e29b-41d4-a716-446655440000";
const picture = (id, name, more = {}) => ({
  type: "image", id, name, mimeType: "image/png", sizeBytes: 2048, previewUrl: "", file: null, ...more,
});
const file = (id, name, mimeType, sizeBytes) => ({ type: "file", id, name, mimeType, sizeBytes, file: null });
const ATTACHED = [
  picture(uuid, "shot.png"),
  picture("p2", "Bildschirmfoto [2] um\\neun.png"),
  picture("p3", "   "),
  picture("with.dots", `${"long name ".repeat(30)}.png`),
  picture("p5", "window.png", { source: { kind: "snap-shot", appName: "Harbour", windowTitle: "Tides" } }),
  file(uuid, "notes.txt", "text/plain", 12),
  file("f2", "a [b].csv", "text/csv", 100_000),
  file("f3", "recording-1700000000001.wav", "audio/wav", 32_044),
];
const A = "![shot.png](t3-context://v1/image/image_a)";
const B = "[notes.txt](t3-context://v1/file/file_b)";
const WORDS = [
  "", " ", "Look here", "Look here ", "Look  here", "Line\n", "a\nb", "```\ncode\n```", "**bold**",
  "hi **bold**", "hi\n**bold** *it* ~~no~~", "`code`", "a**b** `c d`", "``x`` ~y~", "```\n**bold**\n```", "重要**だ**", "- **a *b* c**",
  `${A} `, `Look ${A} here`, `Look ${A}`, `${A} ${A} `, `${A} ${A}`, `${A}${A}`, `x${A}y`, ` ${A}  ${B} `,
  `See ${B} and ${A}, then ${B}.`, `\`\`\`\n${A}\n\`\`\``, `Look ${A} `, `\n${A}\n`, "é 😀 end",
];

const dir = mkdtempSync(join(tmpdir(), "attached-"));
try {
  const tar = join(dir, "source.tar");
  git("archive", "-o", tar, WEB, "packages/shared/src", "packages/contracts/src", "packages/client-runtime/src/composerEditor");
  execFileSync("tar", ["-xf", tar, "-C", dir]);
  for (const name of ["shared", "contracts", "client-runtime"]) {
    symlinkSync(join(upstream, `packages/${name}/node_modules`), join(dir, `packages/${name}/node_modules`));
    writeFileSync(join(dir, `packages/${name}/package.json`), '{"type":"module"}');
  }
  const local = (path) => {
    const to = (target) => relative(dirname(path), join(dir, target)).replace(/^(?!\.)/, "./");
    return readFileSync(path, "utf8")
      .replace(/"@t3tools\/contracts\/settings"/g, () => `"${to("packages/contracts/src/settings.ts")}"`)
      .replace(/"@t3tools\/contracts"/g, () => `"${to("packages/contracts/src/index.ts")}"`)
      .replace(/"@t3tools\/shared\/([\w./-]+)"/g, (_, name) => `"${to(`packages/shared/src/${name}.ts`)}"`);
  };
  const localise = (folder) => {
    for (const entry of readdirSync(join(dir, folder), { withFileTypes: true })) {
      const path = join(dir, folder, entry.name);
      if (entry.isDirectory()) localise(join(folder, entry.name));
      else if (path.endsWith(".ts")) writeFileSync(path, local(path));
    }
  };
  localise("packages/shared/src");
  localise("packages/client-runtime/src/composerEditor");

  const records = git("show", `${WEB}:apps/web/src/lib/composerContextRecords.ts`).toString("utf8");
  const web = join(dir, "packages/shared/src/web.ts");
  writeFileSync(
    web,
    [
      'import { sanitizeComposerContextLabel, toKindScopedComposerContextId } from "./composerContextReferences.ts";',
      'import { voiceMessageDuration } from "./speech.ts";',
      "const msg = (text) => text;",
      "const mSource = (text) => text;",
      // Those of what is no attachment are not asked for here.
      ...["terminalContextRecord", "reviewCommentContextRecord", "previewAnnotationContextRecord"].map(
        (name) => `const ${name} = () => { throw new Error("${name}"); };`,
      ),
      one(records, "imageContextReference"),
      one(records, "fileContextReference"),
      one(records, "attachmentContextRecord"),
      one(records, "buildMessageContext"),
    ].join("\n"),
  );
  const { imageContextReference, fileContextReference, buildMessageContext } = await import(web);
  const inline = await import(
    join(dir, "packages/client-runtime/src/composerEditor/inlineContextReferences.ts")
  );
  const reference = (one) => (one.type === "image" ? imageContextReference(one) : fileContextReference(one));
  const link = (one) => inline.formatInlineContextReference(reference(one));
  const attached = ATTACHED.map((one) => ({ attached: one, link: link(one) }));
  const context = buildMessageContext({
    terminalContexts: [],
    reviewComments: [],
    previewAnnotations: [],
    attachments: ATTACHED.map((attachment, index) => ({ attachment, attachmentId: `stored-${index}` })),
  });
  const words = WORDS.map((text) => {
    const ends = [];
    // Every place between two characters, where no link is.
    let at = 0;
    for (const letter of text.includes("](") ? [] : [...text, ""]) {
      const put = inline.insertInlineContextReference(text, at, reference(ATTACHED[2]));
      ends.push([Buffer.byteLength(text.slice(0, at)), put.prompt, Buffer.byteLength(put.prompt.slice(0, put.cursor))]);
      at += letter.length;
    }
    return {
      words: text,
      ids: inline.collectInlineContextIds(text),
      saysSomething: inline.stripInlineContextReferences(text).trim().length > 0,
      without: inline.removeInlineContextReference(text, "image_a").prompt,
      ensured: inline.ensureInlineContextReferences(text, [
        { kind: "image", contextId: "image_a", label: "shot.png" },
        { kind: "file", contextId: "file_b", label: "notes.txt" },
      ]),
      put: ends,
    };
  });
  writeFileSync(
    new URL("expected/attached_words.json", import.meta.url),
    `${JSON.stringify({ attached, context, words }, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}

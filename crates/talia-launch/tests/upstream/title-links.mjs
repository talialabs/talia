// Runs upstream's own resolveThreadTitleLinks over made-up messages and writes
// down, per case, which addresses it asked about and the text it made. Which of
// them can be read is this script's rule, which the test of the crate repeats:
// the providers' own rule is talia-pull-requests'. Run by regenerate.sh, on
// stdin, in upstream's apps/server.
//
//   node --input-type=module - <out.json> < title-links.mjs
import * as NodeFS from "node:fs";

import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Effect from "effect/Effect";

import * as SourceControlProviderRegistry from "./src/sourceControl/SourceControlProviderRegistry.ts";
import { resolveThreadTitleLinks } from "./src/textGeneration/ThreadTitleLinks.ts";

const [out] = process.argv.slice(2);

const readable = (url) => /\/(?:pull|issues|change)\//.test(url);
const rocket = "\u{1F680}";

const forge = (path) => `https://forge.test/${path}`;
const plain = (title, body) => ({ title, body });

const cases = [
  { message: "Fix pairing" },
  { message: "https://docs.test/guide and nothing else" },
  { message: `Take over ${forge("change/1")}`, subjects: { [forge("change/1")]: plain("Pairing expiry", "Keep remote access.\n\n\"quoted\" \\ and \u2028") } },
  { message: `No body ${forge("change/1")}`, subjects: { [forge("change/1")]: plain("Only a title", null) } },
  {
    message: `**HTTPS://forge.test/change/1**: 看看 ${forge("change/1")}。 ${forge("change/1")}，然后 （${forge("change/1")}） [hTtPs://forge.test/change/1] HTTPS://forge.test/change/1#discussion HTTPS://forge.test/change/1?view=full \`hTtPs://forge.test/change/2\` hTtPs://forge.test/change/2. ${forge("change/3")}`,
    subjects: {
      [forge("change/1")]: plain(`${"t".repeat(299)}${rocket}${"t".repeat(100)}`, `${"b".repeat(1199)}${rocket}${"b".repeat(800)}`),
      [forge("change/2")]: plain(`${"t".repeat(298)}${rocket}${"t".repeat(100)}`, `${"b".repeat(1198)}${rocket}${"b".repeat(800)}`),
    },
  },
  {
    message: `<${forge("change/1")}>|"${forge("change/2")}"'${forge("change/3")}'`,
    subjects: { [forge("change/1")]: plain("one", "1"), [forge("change/2")]: plain("two", "2") },
  },
  { message: `(see ${forge("change/1")}), please!?`, subjects: { [forge("change/1")]: plain("one", "") } },
  { message: `${forge("change/1")}***`, subjects: {} },
  { message: `HTTPS://FORGE.TEST:443/change/1 https://forge.test:8443/change/2`, subjects: { [forge("change/1")]: plain("one", "1") } },
  { message: `https://forge。test/change/1 https://forge.test\\change\\2` },
  { message: `https://user:secret@forge.test/change/1 https:// https://[bad http://forge.test/change/9` },
  { message: `https://forge.test/change/1«quoted» https://forge.test/change/2”and` },
  { message: `https://forge.test/change/1、そして https://forge.test/change/2é。more` },
  { message: `https://forge.test/a/../change/1/. https://forge.test/change/%E2%80%A6` },
  { message: `a\u00a0https://forge.test/change/1\u00a0b\u3000https://forge.test/change/2\ufeffc\u0085d` },
  { message: `${forge("change/1")} ${forge("change/2")}`, subjects: { [forge("change/2")]: plain("two", "2") } },
  { message: `${forge("change/1")} ${forge("change/2")}`, subjects: { [forge("change/1")]: "never", [forge("change/2")]: plain("two", "2") } },
];

const run = (entry) => {
  const asked = [];
  const registry = {
    resolveLink: ({ url }) =>
      Effect.sync(() => {
        asked.push(url.href);
        if (url.username || url.password || !readable(url.href)) return undefined;
        const subject = entry.subjects?.[url.href];
        if (subject === "never") return Effect.never;
        return subject === undefined ? Effect.fail(new Error("cannot be read")) : Effect.succeed(subject);
      }),
  };
  return resolveThreadTitleLinks({ cwd: "/tmp/project", message: entry.message }).pipe(
    Effect.provideService(SourceControlProviderRegistry.SourceControlProviderRegistry, registry),
    Effect.map((linked) => ({ ...entry, asked, linked: linked ?? null })),
  );
};

const recorded = await Effect.runPromise(Effect.forEach(cases, run).pipe(Effect.provide(NodeServices.layer)));
NodeFS.writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);

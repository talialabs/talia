// Writes expected/pull_list_rest.json: what each forge's definition reads out of a checkout command
// (`checkoutCommandArgument`), in the order the registry asks them.
// Needs `. scripts/upstream-env.sh`, then `node pull_list_rest.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });

const forges = [
  "github",
  "gitlab",
  "forgejo",
  "gitcafe",
  "tanstack-source",
  "cursor-origin",
  "azure-devops",
];
const readers = forges.map((forge, index) => {
  const source = read(`packages/source-control-${forge}/src/shared/definition.ts`);
  const pattern = source.match(/^const CHECKOUT_COMMAND = .*;$/m)[0];
  const id = source.match(/^function checkoutCommandId[\s\S]*?\n}\n/m)?.[0] ?? "";
  const reader = source.match(/checkoutCommandArgument: ([\s\S]*?),\n(?:  [/a-zA-Z])/)[1];
  return `const read${index} = (() => {\n${pattern}\n${id}\nreturn ${reader};\n})();`;
});
const host = mkdtempSync(join(realpathSync(tmpdir()), "pull-list-rest-"));
const file = join(host, "readers.ts");
writeFileSync(
  file,
  `${readers.join("\n")}\nexport default [${forges.map((_, index) => `read${index}`)}];\n`,
);
const { default: definitions } = await import(pathToFileURL(file).href);

const url = "https://github.com/lamp/keeper/pull/12";
const inputs = [
  url,
  "12",
  "#12",
  "label:bug",
  `gh pr checkout ${url}`,
  "  gh pr checkout 12  ",
  "GH PR CO 12",
  "gh co 12",
  "gh pr checkout",
  "gh pr view 12",
  "gh  pr\tcheckout 12",
  "gh pr checkout 12 --repo lamp/keeper",
  "glab mr checkout 12",
  "glab mr co 12",
  "fj pr checkout 12",
  "gt pr co 12",
  "tea pr checkout 12",
  "tea pulls checkout 12",
  "tea pull co 12",
  "cafe pr checkout 12",
  "src pr checkout 12",
  "origin pr checkout 12",
  "az repos pr checkout --id 12",
  "az repos pr checkout -i 12",
  "az repos pr checkout --id=12",
  "az repos pr checkout 12",
  "az repos pr checkout --output table --id 7",
  "az repos pr checkout --id",
  "git checkout main",
];
const out = inputs.map((input) => {
  const argument = definitions.map((read) => read(input.trim())).find((said) => said !== null);
  return { input, argument: argument ?? null };
});
rmSync(host, { recursive: true });
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_list_rest.json", import.meta.url),
  `${JSON.stringify(out, null, 1)}\n`,
);

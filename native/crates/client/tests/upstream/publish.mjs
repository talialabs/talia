// Writes expected/publish.json: the hosts the web app's "Publish repository" dialog knows, which of
// them it offers, and whether it takes one as ready, from its own code. Needs
// `. scripts/upstream-env.sh`, then `node publish.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8" });
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  "packages/client-runtime/src/sourceControlClients.ts",
  "packages/source-control-definitions", "packages/source-control-*/src/shared"]);
const at = (path) => pathToFileURL(join(upstream, path)).href;
const { sourceControlClients } = await import(at("packages/client-runtime/src/sourceControlClients.ts"));

const dir = mkdtempSync(join(tmpdir(), "publish-"));
try {
  const dialog = read("apps/web/src/components/PublishRepositoryDialog.tsx");
  const cut = (pattern) => {
    const found = dialog.match(pattern);
    if (found === null) throw new Error(`not found: ${pattern}`);
    return found[0];
  };
  writeFileSync(
    join(dir, "logic.ts"),
    `const msg = (first, ...values) =>
  typeof first === "string" ? first : first.reduce((out, part, i) => {
    const value = values[i];
    return out + part + (value === undefined ? "" : Object.values(value)[0]);
  }, "");
const mSource = (text) => text;
const sourceControlInstallHintText = (hint) => hint;
const Option = { getOrNull: (value) => (value._tag === "Some" ? value.value : null) };
${cut(/^const TILE_ORDER[\s\S]*?\n];\n/m)}
${cut(/^const TILE_LABELS[\s\S]*?\n};\n/m)}
${cut(/^const tileRank = [\s\S]*?\n};\n/m)}
export ${cut(/^function getPublishProviderReadiness\([\s\S]*?\n}\n/m)}
export { TILE_LABELS, tileRank };
`,
  );
  const logic = await import(pathToFileURL(join(dir, "logic.ts")).href);

  const hosts = sourceControlClients.definitions
    .toSorted((left, right) => logic.tileRank(left.kind) - logic.tileRank(right.kind))
    .map((definition) => {
      const segment = definition.repositoryPathHint.split("/")[0] ?? "owner";
      return {
        kind: definition.kind,
        label: definition.pickerLabel,
        tile: logic.TILE_LABELS[definition.kind] ?? definition.pickerLabel,
        owner: segment.charAt(0).toUpperCase() + segment.slice(1),
        signedIn: definition.publishHost("git.example.invalid"),
        unsigned: definition.publishHost(null),
        offeredByDefault: definition.kind === sourceControlClients.get(undefined).kind,
      };
    });

  const some = (value) => ({ _tag: "Some", value });
  const none = { _tag: "None" };
  const readiness = [];
  for (const status of ["available", "missing"]) {
    for (const auth of ["authenticated", "unauthenticated", "unknown"]) {
      for (const detail of [none, some("Run the sign-in of the tool.")]) {
        const item = {
          kind: "github", label: "GitHub", status, installHint: "Install the tool.",
          auth: { status: auth, account: none, host: none, detail },
        };
        const found = logic.getPublishProviderReadiness({
          provider: "github", sourceControlProviders: [item],
        });
        readiness.push({ item, ready: found.ready, hint: found.hint });
      }
    }
  }
  const unseen = logic.getPublishProviderReadiness({ provider: "github", sourceControlProviders: [] });
  readiness.push({ item: null, ready: unseen.ready, hint: unseen.hint });

  mkdirSync(join(import.meta.dirname, "expected"), { recursive: true });
  writeFileSync(
    join(import.meta.dirname, "expected/publish.json"),
    `${JSON.stringify({ hosts, readiness })}\n`,
  );
  console.log(hosts.length, readiness.length);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

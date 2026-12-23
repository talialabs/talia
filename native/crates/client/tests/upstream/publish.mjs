// Writes expected/publish.json: what the web app's definitions say of each code host in the dialog
// that publishes a repository. The order of the tiles and their two short names are copied from
// `PublishRepositoryDialog.tsx` (TILE_ORDER, TILE_LABELS), which only React can run. Needs
// `. scripts/upstream-env.sh`, then `node publish.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const changed = execFileSync("git", ["-C", upstream, "diff", "--name-only", "HEAD", WEB, "--",
  "packages/source-control-*/src/shared", "packages/source-control-definitions/src"]).toString().trim();
if (changed) throw new Error(`differs from the web commit: ${changed}`);
const load = (path) => import(join(upstream, path));
await load("packages/shared/src/testing/i18n.ts");
const { sourceControlClients } = await load("packages/client-runtime/src/sourceControlClients.ts");

const ORDER = ["github", "gitlab", "bitbucket", "forgejo", "azure-devops", "gitcafe"];
const TILES = { forgejo: "Forgejo", "azure-devops": "Azure" };
const rank = (kind) => (ORDER.includes(kind) ? ORDER.indexOf(kind) : ORDER.length);
const hosts = sourceControlClients.definitions
  .toSorted((left, right) => rank(left.kind) - rank(right.kind))
  .map((one) => {
    const owner = one.repositoryPathHint.split("/")[0] ?? "owner";
    return {
      kind: one.kind,
      pickerLabel: one.pickerLabel,
      tileLabel: TILES[one.kind] ?? one.pickerLabel,
      ownerLabel: owner.charAt(0).toUpperCase() + owner.slice(1),
      host: one.publishHost(null),
      signedInHost: one.publishHost("git.example.com"),
    };
  });
const out = join(import.meta.dirname, "expected");
mkdirSync(out, { recursive: true });
writeFileSync(join(out, "publish.json"), `${JSON.stringify({ hosts }, null, 1)}\n`);

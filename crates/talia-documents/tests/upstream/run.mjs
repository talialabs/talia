// Upstream's worker over every file of a folder. Run from apps/server of the
// patched copy, which records what it says.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const worker = NodeURL.pathToFileURL(NodePath.resolve("src/provider/documentTextWorker.ts"));
const { extractDocumentText } = await import(worker.href);
const folder = process.argv[2];
for (const name of NodeFS.readdirSync(folder).sort()) {
  await extractDocumentText(NodePath.join(folder, name), NodePath.extname(name)).catch(() => {});
}

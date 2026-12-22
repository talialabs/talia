// Turns every call of upstream's extractDocumentText into a recorded case: the
// file it read and the text it wrote, or that it failed. Run on a copy of
// upstream (see record.sh); it edits that copy only.
import * as NodeFS from "node:fs";

const worker = "apps/server/src/provider/documentTextWorker.ts";
const source = NodeFS.readFileSync(worker, "utf8");
const marked = "export async function extractDocumentText(";
if (!source.includes(marked)) throw new Error("upstream changed: " + marked);
NodeFS.writeFileSync(
  worker,
  source.replace(marked, "async function readDocumentText(") +
    `
export async function extractDocumentText(path: string, extension: string): Promise<string> {
  const record = process.env.TALIA_RECORD;
  let text: string | undefined;
  try {
    text = await readDocumentText(path, extension);
    return text;
  } finally {
    if (record) {
      const fs = await import("node:fs");
      const crypto = await import("node:crypto");
      const data = fs.readFileSync(path);
      const key = crypto.createHash("sha256").update(extension).update(data).digest("hex");
      const name = record + "/" + key.slice(0, 16);
      fs.writeFileSync(name + extension, data);
      if (text === undefined) fs.writeFileSync(name + ".failed", "");
      else fs.writeFileSync(name + ".txt", text);
    }
  }
}
`,
);

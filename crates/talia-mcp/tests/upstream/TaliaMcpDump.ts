// talia: helpers for the MCP recorders. Not upstream code. See record.sh.
import * as NodeFs from "node:fs";
import * as NodePath from "node:path";

export const DUMP_FORMAT = 1;

export const dumpDir = (): string | undefined => {
  const dir = process.env.TALIA_DUMP_DIR;
  return dir === undefined || dir.length === 0 ? undefined : dir;
};

export const writeText = (relativePath: string, text: string): void => {
  const dir = dumpDir();
  if (dir === undefined) return;
  const file = NodePath.join(dir, relativePath);
  NodeFs.mkdirSync(NodePath.dirname(file), { recursive: true });
  NodeFs.writeFileSync(file, text);
};

/** Keys in the order they were inserted; two-space indent; trailing newline. */
export const writeJson = (relativePath: string, value: unknown): void =>
  writeText(relativePath, `${JSON.stringify(value, null, 2)}\n`);

export const header = () => ({
  format: DUMP_FORMAT,
  upstreamCommit: process.env.TALIA_UPSTREAM_COMMIT ?? null,
});

/** A text body as JSON when it parses, else the text. */
export const parseBody = (
  contentType: string | undefined,
  text: string,
): { readonly kind: "empty" | "json" | "sse" | "text"; readonly value: unknown } => {
  if (text.length === 0) return { kind: "empty", value: null };
  if (contentType?.startsWith("text/event-stream")) {
    const events: Array<{ event: string | null; id: string | null; data: unknown }> = [];
    for (const block of text.split(/\r?\n\r?\n/)) {
      if (block.trim().length === 0) continue;
      let event: string | null = null;
      let id: string | null = null;
      const data: Array<string> = [];
      for (const line of block.split(/\r?\n/)) {
        if (line.startsWith("event:")) event = line.slice(6).trim();
        else if (line.startsWith("id:")) id = line.slice(3).trim();
        else if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /, ""));
      }
      const joined = data.join("\n");
      let parsed: unknown = joined;
      try {
        parsed = JSON.parse(joined);
      } catch {
        // keep the text
      }
      events.push({ event, id, data: parsed });
    }
    return { kind: "sse", value: events };
  }
  try {
    return { kind: "json", value: JSON.parse(text) };
  } catch {
    return { kind: "text", value: text };
  }
};

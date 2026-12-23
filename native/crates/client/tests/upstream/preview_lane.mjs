// Writes `expected/preview_lane.json`: where the web app's `chatCanvasLayout.ts` lays an HTML
// preview, without a mini player or a details card over the conversation. Needs
// `. scripts/upstream-env.sh`, then `node preview_lane.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const source = execFileSync("git", ["-C", upstream, "show", `${WEB}:apps/web/src/components/chat/chatCanvasLayout.ts`]).toString("utf8");

const dir = mkdtempSync(join(tmpdir(), "preview-lane-"));
try {
  // The mini player's own module is not called without one.
  const stub = "const clampPreviewMiniPlayerPosition: any = null, resolvePreviewMiniPlayerFrame: any = null, PREVIEW_MINI_PLAYER_MIN_SIZE: any = { width: 0, height: 0 };\n";
  writeFileSync(join(dir, "layout.mts"), stub + source.replace(/^import [\s\S]*?;\n/gm, ""));
  const { resolveChatCanvasLayout } = await import(join(dir, "layout.mts"));
  const cases = [];
  for (const room of [320, 700, 768, 800, 900, 1100, 1200, 1500, 2200]) {
    for (const column of [720, 1152, 100000]) {
      for (const widest of [1152, 100000]) {
        const padding = 24;
        const { chat, htmlPreview } = resolveChatCanvasLayout({
          container: { width: room, height: 800 },
          preview: null,
          padding,
          maxChatWidth: column,
          maxHtmlPreviewWidth: Math.min(widest, room),
        });
        cases.push([room, column, widest, padding, htmlPreview.left - chat.left, htmlPreview.width]);
      }
    }
  }
  writeFileSync(new URL("expected/preview_lane.json", import.meta.url), `${JSON.stringify(cases)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

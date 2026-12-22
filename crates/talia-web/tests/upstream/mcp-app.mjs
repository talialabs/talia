// Writes the scripts upstream puts into an MCP app's document
// (src/scripts/mcp-app-*.html) and expected/mcp-app.json, what the served
// document is for some pages. Both from upstream's own functions.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const app = await import(
  pathToFileURL(join(process.env.TALIA_UPSTREAM, "packages/shared/src/mcpApp.ts")).href
);

const script = (name, text) => writeFileSync(join(here, "../../src/scripts", name), text);
const doctype = "<!doctype html>";
script("mcp-app-theme.html", app.injectMcpAppThemeBootstrap("").slice(doctype.length));
script("mcp-app-cookie.html", app.injectMcpAppCookieBootstrap(""));
script("mcp-app-document.html", app.injectMcpAppDocumentBootstrap("", "__PROOF__").slice(doctype.length));

const meta = '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'">';
const pages = [
  "",
  "<p>hi</p>",
  doctype + "<p></p>",
  "\uFEFF \n<!DOCTYPE HTML >\n<p></p>",
  `${doctype}${meta}<p></p>`,
  `${doctype}\n  ${meta}<p></p>`,
  `${meta}<p></p>`,
  '<!doctype html PUBLIC "x"><p></p>',
  `<p></p>${doctype}`,
];
const proofs = [null, "a-proof_1", '</script>"'];
const served = pages.flatMap((page) =>
  proofs.map((proof) => {
    const html = app.injectMcpAppCookieBootstrap(app.injectMcpAppThemeBootstrap(page));
    return {
      page,
      proof,
      framed: app.injectMcpAppDocumentBootstrap(html, proof ?? undefined),
      fetched: html,
    };
  }),
);
writeFileSync(join(here, "expected/mcp-app.json"), `${JSON.stringify(served, null, 1)}\n`);

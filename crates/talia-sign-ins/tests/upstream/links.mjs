// What upstream's `ClaudeAuth.ts` makes of a line that `claude auth login`
// prints or a link it opens. Run by regenerate.sh.
import * as NodeFS from "node:fs";

import {
  claudeSignInUrl,
  claudeSignInUsesLoopbackCallback,
  extractClaudeSignInUrl,
} from "./src/provider/ClaudeAuth.ts";

const [out] = process.argv.slice(2);
const link = "https://claude.ai/oauth/authorize?code=true&state=s";
const back = (uri) => `https://claude.ai/oauth/authorize?redirect_uri=${encodeURIComponent(uri)}`;

const lines = [
  "",
  link,
  ` ${link}\t`,
  `\ufeff${link}\u00a0`,
  `If the browser didn't open, visit: ${link}`,
  `(${link}).`,
  `"${link}"]>!?`,
  `\u001b[4mOpen (${link}).\u001b[0m`,
  `\u001b]8;;${link}\u0007link\u001b]8;;\u001b\\ then ${link}`,
  `\u001b[1;36mhttps://claude\u001b[0m.ai/login`,
  `xhttps://claude.ai/a https://evil.test/ https://console.anthropic.com/b`,
  `https://evil.test/?next=${link}`,
  "https:// claude.ai",
  "HTTPS://CLAUDE.AI/x",
  "http://claude.ai/oauth/authorize",
  "https://claude.ai.evil.test/oauth",
  "https://evilclaude.ai/oauth",
  "https://platform.claude.com/oauth/code",
  "https://claude.com",
  "https://claude.ai:8443/x",
  "https://claude.ai./x",
  "https://user:pass@claude.ai/oauth",
  "https://user@claude.ai/oauth",
  "https://:@claude.ai/oauth",
  "https://@claude.ai/oauth",
  "https://cl%61ude.ai/x",
  "https://claude.ai\\@evil.test/",
  "https://evil.test\\@claude.ai/",
  "https://claude.ai/a\u2028b",
  "https://claude.ai/ü",
  "https://claude.ai/" + "a".repeat(16_384 - 18),
  "https://claude.ai/" + "a".repeat(16_384 - 17),
  "javascript:alert(1)",
  "//claude.ai/x",
];

const opened = [
  "",
  link,
  back("http://localhost:40123/callback"),
  back("http://127.0.0.1:54321/cb"),
  back("http://127.1:54321/cb"),
  back("http://[::1]:54321/cb"),
  back("http://[0:0:0:0:0:0:0:1]:54321/cb"),
  back("http://localhost.:54321/cb"),
  back("http://LOCALHOST/cb"),
  back("HTTP://localhost:80/cb"),
  back("https://platform.claude.com/oauth/code/callback"),
  back("https://localhost:40123/callback"),
  back("http://localhost:0/callback"),
  back("http://user:pass@localhost:40123/callback"),
  back("http://user@localhost:40123/callback"),
  back("http://localhost.evil.test:40123/callback"),
  back("http://127.0.0.2:40123/callback"),
  back("http://0.0.0.0:40123/callback"),
  back("/callback"),
  back(""),
  "https://claude.ai/?redirect_uri=http://localhost:1/&redirect_uri=https://x.test/",
  "https://claude.ai/?redirect_uri=https://x.test/&redirect_uri=http://localhost:1/",
  "https://claude.ai/#redirect_uri=http://localhost:1/",
];

NodeFS.writeFileSync(
  out,
  `${JSON.stringify(
    {
      lines: lines.map((line) => ({
        line,
        url: claudeSignInUrl(line) ?? null,
        printed: extractClaudeSignInUrl(line) ?? null,
      })),
      opened: opened.map((url) => ({ url, returns: claudeSignInUsesLoopbackCallback(url) })),
    },
    null,
    1,
  )}\n`,
);

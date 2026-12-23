// Writes expected/outside-links.json: what the desktop app makes of a link it is opened with, run from
// upstream's own code (`readPairingAppLink`, `promptLinkAppPath`, the two prompt link readers, and
// the choices of model and project a new-thread link makes). Needs `. scripts/upstream-env.sh`,
// then `node outside-links.mjs`. The app's scheme stands in the cases where upstream's stands for it.
import { mkdirSync, writeFileSync } from "node:fs";

const from = (path) => import(`${process.env.TALIA_UPSTREAM}/packages/${path}`);
const { readPairingAppLink } = await from("shared/src/remote.ts");
const { promptLinkAppPath, parseThreadLinkPrompt } = await from("shared/src/promptLinks.ts");
const { parseNewThreadLink, resolvePromptLinkModelSelection, findPromptLinkProjects } = await from(
  "client-runtime/src/promptLinks.ts",
);

const e = encodeURIComponent;
const fresh = (query) => `talia://new?${query}`;
const prompt = (text) => fresh(`prompt=${e(text)}`);
const repo = (name) => fresh(`prompt=hi&repo=${e(name)}`);
const code = e("http://127.0.0.1:3773/pair#token=ABCDEFGH2345");

const CASES = [
  `talia://pair?pairingUrl=${code}`,
  `talia://pair/?pairingUrl=%20${code}%20`,
  `talia://pair/x?pairingUrl=${code}`,
  `talia://pair`,
  `talia://pair?pairingUrl=%20`,
  `talia://new?prompt=Fix+the%20bug`,
  `talia://new/?prompt=hi`,
  `talia://new`,
  `talia://new?prompt=`,
  `talia://new?prompt=%20%20`,
  `talia://new?prompt=one&prompt=two`,
  `talia://new?prompt=%ff`,
  `talia://new/more?prompt=hi`,
  `talia://newer?prompt=hi`,
  `talia://settings`,
  `talia://threads/env-1/thread-1`,
  `talia://threads/env-1/thread-1/`,
  `talia://threads/env-1/thread-1?prompt=go%20on`,
  `talia://threads/env%2D1/thread%3Aone`,
  `talia://threads/env-1`,
  `talia://threads/env-1/thread-1/more`,
  `https://app.t3.codes/new?prompt=hi`,
  `https://app.t3.codes/new/?prompt=hi`,
  `https://APP.t3.codes:443/new?prompt=hi`,
  `http://app.t3.codes/new?prompt=hi`,
  `https://app.t3.codes.example.test/new?prompt=hi`,
  `https://app.t3.codes/threads/env-1/thread-1`,
  `https://app.t3.codes/env-1/thread-1?prompt=go`,
  `https://app.t3.codes/env-1/thread-1`,
  `https://app.t3.codes/settings`,
  prompt("a\r\nb\rc d e"),
  prompt("\n\n  indented\n  more  \n"),
  prompt("  one line  "),
  prompt("  /compact now\n  and then"),
  prompt("  /srv/tower\n  is the folder"),
  prompt("see​‎‮ this⁦⁩﻿\u{E0041}\u{E007F}"),
  prompt("bell\u{7} del\u{7F} nel\u{85} soft­ tab\there"),
  prompt("family \u{1F468}‍\u{1F469} a‍b ‍x x‍"),
  prompt("heart ❤️‍\u{1F525} kept, letter︀︎ kept︎"),
  prompt("​‌"),
  repo("octo/lamp"),
  repo(" octo/lamp.git "),
  repo("https://www.GitHub.com/Octo/Lamp.git/"),
  repo("http://github.com/octo/lamp"),
  repo("https://gitlab.com/group/sub/lamp"),
  repo("lamp"),
  repo("../lamp"),
  repo("octo/.."),
  repo("-octo/lamp"),
  repo("git@github.com:octo/lamp"),
  repo("file:///srv/lamp"),
  fresh("repo=octo/lamp"),
  fresh("prompt=hi&provider=%20Claude%20&model=%20opus%20"),
  fresh("prompt=hi&provider=&model="),
  fresh("pr=octo/lamp%2312"),
  fresh(`pr=${e("octo/lamp#12")}`),
  fresh(`pr=${e("octo/lamp/12")}`),
  fresh(`pr=${e(" Octo/Lamp#12 ")}`),
  fresh(`pr=${e("octo/lamp.git#3")}`),
  fresh(`pr=${e("octo/lamp#0")}`),
  fresh(`pr=${e("octo/lamp")}`),
  fresh(`pr=${e("-octo/lamp#1")}`),
  fresh(`pr=${e("octo/..#1")}`),
  fresh(`pr=${e("https://github.com/Octo/Lamp/pull/12")}`),
  fresh(`pr=${e("https://github.com/octo/lamp/pull/12/files?x=1#y")}`),
  fresh(`pr=${e("http://www.github.com/octo/lamp/pull/2")}`),
  fresh(`pr=${e("https://github.acme.test/octo/lamp/pull/4")}`),
  fresh(`pr=${e("https://acme.ghe.com/octo/lamp/pull/4")}`),
  fresh(`pr=${e("https://gitlab.com/group/sub/lamp/-/merge_requests/7")}`),
  fresh(`pr=${e("https://gitlab.acme.test/group/lamp/-/merge_requests/7")}`),
  fresh(`pr=${e("https://codeberg.org/octo/lamp/pulls/5")}`),
  fresh(`pr=${e("https://bitbucket.org/octo/lamp/pull-requests/6")}`),
  fresh(`pr=${e("https://dev.azure.com/org/proj/_git/lamp/pullrequest/8")}`),
  fresh(`pr=${e("https://org.visualstudio.com/proj/_git/lamp/pullrequest/8")}`),
  fresh(`pr=${e("https://git.cafe/octo/lamp/pull/9")}`),
  fresh(`pr=${e("https://git.cafe/octo/lamp/pulls/9")}`),
  fresh(`pr=${e("https://source.tanstack.com/@octo/lamp/pull/10")}`),
  fresh(`pr=${e("https://cursor.com/codebase/octo/lamp/pull/11")}`),
  fresh(`pr=${e("https://example.test/octo/lamp/pull/1")}`),
  fresh(`pr=${e("https://github.com/octo/lamp/issues/1")}`),
  fresh(`pr=${e("git@github.com:octo/lamp#1")}`),
  fresh(`pr=${e("12")}`),
  fresh(`pr=${e("")}`),
  fresh(`pr=${e("octo/lamp#1")}&prompt=Trim%20it&repo=lamp&provider=claude`),
  fresh(`pr=${e("octo/lamp#1")}&prompt=%E2%80%8B`),
  fresh(`pr=octo/lamp%231&prompt=%20`),
  repo("https://example.test/octo/lamp"),
  repo("https://github.com/octo/lamp/pull/12"),
  repo("https://github.com/octo/lamp/issues/3"),
  repo("https://gitlab.acme.test/group/lamp"),
  repo("https://codeberg.org/octo/lamp"),
  repo("https://bitbucket.org/octo/lamp"),
  repo("https://dev.azure.com/org/proj/_git/lamp"),
  repo("https://git.cafe/octo/lamp"),
  repo("http://gitlab.com:8443/group/lamp"),
  `talia://new?prompt=${"%E2%80%8B"}&repo=lamp`,
];

const KINDS = [
  [/longer than/, "too-long"],
  [/only hidden/, "only-hidden"],
  [/pull request/, "pull-request"],
  [/no prompt/, "no-prompt"],
  [/repository/, "repository"],
];
const failed = (error) => {
  const kind = KINDS.find(([words]) => words.test(error));
  if (!kind) throw new Error(`upstream says something new: ${error}`);
  return { error: kind[1] };
};
const shown = (found) => found && { text: found.text, hidden: found.hiddenCharacters };

function read(link) {
  const pairing = readPairingAppLink(link);
  if (pairing !== null) return { pairing };
  const path = promptLinkAppPath(link);
  if (path === null) return null;
  const at = path.indexOf("?");
  const [route, search] = at < 0 ? [path, ""] : [path.slice(0, at), path.slice(at)];
  if (route === "/new") {
    const result = parseNewThreadLink(search, (message) => JSON.stringify(message));
    if (!result.ok) return failed(result.error);
    if (result.value.kind === "pull-request") {
      const { pullRequest, prompt } = result.value;
      const { host, path, url } = pullRequest.repository;
      return {
        pull: { host, path, clone: url, number: pullRequest.number, url: pullRequest.url },
        prompt: shown(prompt),
      };
    }
    const { repository, provider, model } = result.value;
    return {
      new: shown(result.value.prompt),
      repository: repository && {
        host: repository.host,
        path: repository.path,
        clone: repository.url,
      },
      provider,
      model,
    };
  }
  const [, environment, thread] = route.split("/").map(decodeURIComponent);
  const result = parseThreadLinkPrompt(search);
  if (!result.ok) return failed(result.error);
  return { thread: [environment, thread], prompt: shown(result.value) };
}

const asked = (link) => read(link.replace(/^talia:/, "t3code:"));
const cases = CASES.map((link) => [link, asked(link)]);
// The longest prompts, told by what they repeat so that they are not kept whole.
const long = [
  ["a", 8000, ""],
  ["a", 8001, ""],
  ["\u{1F600}", 4000, ""],
  ["\u{1F600}", 4000, "a"],
].map(([unit, count, more]) => {
  const found = asked(prompt(unit.repeat(count) + more));
  return [unit, count, more, found.error ?? null];
});

const model = (slug, name, more = {}) => ({ slug, name, ...more });
const provider = (instanceId, driver, status, models, more = {}) => ({
  instanceId,
  driver,
  status,
  enabled: true,
  models,
  ...more,
});
const providers = [
  provider("claude-off", "claudeAgent", "ready", [model("claude-x", "X")], { enabled: false }),
  provider("claude-warn", "claudeAgent", "warning", [model("claude-w", "Warned")]),
  provider("claude", "claudeAgent", "ready", [
    model("claude-sonnet", "Sonnet", { aliases: ["quick"] }),
    model("claude-opus", "Opus", { isDefault: true }),
  ]),
  provider("codex", "codex", "ready", [model("gpt-5.4", "GPT"), model("gpt-5.3-codex", "Codex")]),
  provider("grok", "grok", "error", [model("grok-1", "Grok")]),
  provider("pi", "pi", "ready", [model("pi-1", "Pi")], { availability: "unavailable" }),
  provider("kiro", "kiro", "ready", []),
];
const ASKED = [
  ["claude", null],
  ["claude", "claude-sonnet"],
  ["claude", "opus"],
  ["claude", "QUICK"],
  ["claude", "warned"],
  ["claude", "none such"],
  ["claudeagent", null],
  ["codex", "5.4"],
  ["codex", "gpt-5.3"],
  ["codex", null],
  ["grok", null],
  ["pi", null],
  ["kiro", null],
  ["nobody", null],
];
const choices = ASKED.map(([name, wanted]) => {
  const found = resolvePromptLinkModelSelection(providers, { provider: name, model: wanted });
  return [
    name,
    wanted,
    found && {
      instance: found.selection.instanceId,
      model: found.selection.model,
      exact: found.exact,
    },
  ];
});

const project = (id, canonicalKey, origin) => ({
  id,
  repositoryIdentity: canonicalKey && {
    canonicalKey,
    ...(origin ? { origin: { canonicalKey: origin } } : {}),
  },
});
const projects = [
  project("plain", "github.com/octo/lamp"),
  project("fork", "github.com/me/lamp", "github.com/octo/lamp"),
  project("mirror", "git.cafe/octo/lamp"),
  project("other", "github.com/octo/lamp-2"),
  project("lab", "gitlab.com/octo/lamp"),
  project("none", null),
  // One repository that its forge gives more than one address.
  project("azure-old", "org.visualstudio.com/proj/_git/lamp"),
  project("azure-ssh", "ssh.dev.azure.com/v3/org2/proj/lamp"),
  project("azure-new", "dev.azure.com/org3/proj/_git/lamp"),
  project("stack", "source.tanstack.com/@octo/lamp"),
  project("alt", "altssh.gitlab.com/octo/alt"),
];
const matched = [
  { host: "github.com", path: "Octo/Lamp" },
  { host: "gitlab.com", path: "octo/lamp" },
  { host: "git.cafe", path: "octo/lamp" },
  { host: "github.com", path: "octo/none" },
  { host: "dev.azure.com", path: "org/proj/_git/lamp" },
  { host: "org.visualstudio.com", path: "proj/_git/lamp" },
  { host: "dev.azure.com", path: "org2/proj/_git/lamp" },
  { host: "org3.visualstudio.com", path: "proj/_git/lamp" },
  { host: "source.tanstack.com", path: "octo/lamp" },
  { host: "source.tanstack.com", path: "@octo/lamp" },
  { host: "gitlab.com", path: "octo/alt" },
].map((repository) => [repository, findPromptLinkProjects(projects, repository).map((p) => p.id)]);

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/outside-links.json", import.meta.url),
  `${JSON.stringify({ cases, long, providers, choices, projects, matched }, null, 1)}\n`,
);

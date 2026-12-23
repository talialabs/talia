// Writes expected/pull_media.json: which addresses the web app has its server fetch with the host's
// credential, where a changed picture of a diff is, which paths are pictures, and which lines of a
// text its `splitPullRequestBody` draws as media.
// Needs `. scripts/upstream-env.sh`, then `node pull_media.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });

const host = mkdtempSync(join(realpathSync(tmpdir()), "pull-media-"));
const module = async (name, source) => {
  const file = join(host, name);
  writeFileSync(file, source);
  return import(pathToFileURL(file).href);
};
const only = (source) => source.replace(/^import type [\s\S]*?;\n/gm, "");

const github = await module(
  "github.ts",
  only(read("packages/source-control-github/src/shared/gitHubMedia.ts")),
);
const gitlab = await module(
  "gitlab.ts",
  only(read("packages/source-control-gitlab/src/shared/gitLabMedia.ts")),
);
const tanstackSource = read("packages/source-control-tanstack-source/src/shared/definition.ts");
const line = (start) => {
  const found = tanstackSource.match(new RegExp(`^(export )?const ${start}\\b.*;\\n`, "m"));
  if (!found) throw new Error(`no ${start}`);
  return found[0];
};
const body = tanstackSource.match(/^function tanStackSourceMediaUrl\b[\s\S]*?\n}\n/m);
if (!body) throw new Error("no tanStackSourceMediaUrl");
const tanstack = await module(
  "tanstack.ts",
  ["TANSTACK_SOURCE_HOST", "ASSET_PATH", "PINNED_VERSION", "isTanStackSourceHost"].map(line).join("") +
    `export ${body[0]}`,
);
const preview = read("packages/shared/src/mediaPreview.ts");
const list = preview.match(/WORKSPACE_IMAGE_PREVIEW_EXTENSIONS = \[[\s\S]*?\] as const;/);
const check = preview.match(/export function isWorkspaceImagePreviewPath[\s\S]*?\n}\n/);
if (!list || !check) throw new Error("no image preview paths");
const previews = await module("preview.ts", `export const ${list[0]}\n${check[0]}`);

const SHA = "0123456789abcdef0123456789abcdef01234567";
const HEX = "0123456789abcdef0123456789ABCDEF";
const addresses = [
  "https://github.com/user-attachments/assets/1a2b-3c_d",
  "https://www.github.com/user-attachments/assets/1a2b",
  "https://github.com/user-attachments/assets/1a2b?x=1",
  "https://github.com/user-attachments/assets/a.png",
  "https://github.com/user-attachments/files/1/a.png",
  "https://github.com/o/r/assets/12/ab-c",
  "https://github.com/o/r/assets/x/ab-c",
  "https://github.com/o/r/blob/main/a b.png",
  `https://github.com/o/r/raw/${SHA}/dir/a.png?raw=true`,
  "https://github.com/o/r/raw/main/dir/",
  "https://github.com/o/r/pull/3",
  "https://raw.githubusercontent.com/o/r/main/a.png",
  "https://RAW.githubusercontent.com/o/r/main/a.png?token=1",
  "https://media.githubusercontent.com/media/o/r/main/a.png",
  "https://private-user-images.githubusercontent.com/1/a.png?jwt=x",
  "http://github.com/user-attachments/assets/1a2b",
  "https://example.com/a.png",
  `https://gitlab.com/group/sub/project/uploads/${HEX}/shot.png`,
  `https://gitlab.example.com:8443/-/project/42/uploads/${HEX}/shot%20one.png`,
  `https://gitlab.com/group/-/uploads/${HEX}/shot.png`,
  `https://user@gitlab.com/g/p/uploads/${HEX}/shot.png`,
  "https://gitlab.com/g/p/uploads/short/shot.png",
  `https://gitlab.com/uploads/${HEX}/shot.png`,
  "https://source.tanstack.com/@TanStack/router/assets/pr/shot.png",
  "https://source.tanstack.com/%40o/n/assets/a.png?v=3&x=1",
  "https://source.tanstack.com/o/n/assets/a.png?v=three",
  "https://source.tanstack.com:8080/o/n/assets/a.png",
  "https://source.tanstack.com/o/n/assets/",
  "https://source.tanstack.com/o/n/files/a.png",
];
const mediaUrl = (address) => {
  const url = URL.parse(address);
  if (url === null) return null;
  const found = github.gitHubMediaUrl(url) ?? gitlab.gitLabMediaUrl(url) ?? tanstack.tanStackSourceMediaUrl(url);
  return found?.fetchUrl ?? null;
};

const paths = ["a.png", "A.PNG", "dir/b.jfif", "c.svg", "d.heic", "e.txt", "png", "f.png.bak", "g.webm", "h.TIFF"];
const raws = [
  { page: "https://github.com/o/r/pull/3", sha: SHA, path: "dir/a shot#1.png" },
  { page: "https://github.com/o/r/pull/3", sha: SHA, path: "ü/(x)!'.png" },
  { page: "https://github.com/o/r/pull/3", sha: "abc1234", path: "a.png" },
  { page: "https://ghe.example.com/o/r/pull/3", sha: SHA, path: "a.png" },
].map((one) => {
  const repositoryUrl = one.page.replace(/\/pull\/\d+$/, "");
  return { ...one, url: github.gitHubRawFileUrl({ repositoryUrl, sha: one.sha, path: one.path }) };
});

// The splitter itself, with upstream's own markdown helpers beside it.
mkdirSync(join(host, "shared"));
symlinkSync(
  join(process.env.TALIA_UPSTREAM, "packages/shared/node_modules"),
  join(host, "node_modules"),
);
const shared = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "ls-tree", "--name-only", WEB, "packages/shared/src/"],
  { encoding: "utf8" },
);
for (const path of shared.split("\n")) {
  const name = path.split("/").pop();
  if (name.endsWith(".ts") && !name.endsWith(".test.ts")) {
    writeFileSync(join(host, "shared", name), read(path));
  }
}
const clients = `
import * as github from "./github.ts";
import * as gitlab from "./gitlab.ts";
import * as tanstack from "./tanstack.ts";
const sourceControlClients = {
  mediaUrl(address) {
    const url = URL.parse(address);
    if (url === null) return null;
    return github.gitHubMediaUrl(url) ?? gitlab.gitLabMediaUrl(url) ?? tanstack.tanStackSourceMediaUrl(url);
  },
};
const GITHUB_EMOJI_ALIASES = {};
`;
let splitter = read("packages/client-runtime/src/pullRequestMarkdown.ts");
const from = splitter.indexOf("export function makePullRequestMediaKindAtom");
const to = splitter.indexOf("function tableRows");
if (from < 0 || to < 0) throw new Error("the splitter has moved");
splitter = (splitter.slice(0, from) + splitter.slice(to))
  .replace(/^import .*(effect|githubEmojiAliases|sourceControlClients).*\n/gm, "")
  .replace(/"@t3tools\/shared\/(\w+)"/g, '"./shared/$1.ts"');
const { splitPullRequestBody } = await module("split.ts", clients + splitter);

const ATTACHED = "https://github.com/user-attachments/assets/1a2b-3c";
const bodies = [
  "https://x.invalid/shot.png",
  "<https://x.invalid/shot.gif>",
  "Look:\n\nhttps://x.invalid/a.JPG\n\nand https://x.invalid/b.png inline",
  "[the lamp](https://x.invalid/lamp.png)",
  "[a [nested] label](https://x.invalid/lamp.webp \"title\")",
  "[docs](https://x.invalid/page)",
  "[one](https://x.invalid/a.png) and more",
  `${ATTACHED}`,
  `[clip](${ATTACHED})`,
  "https://x.invalid/clip.mp4",
  "```\nhttps://x.invalid/no.png\n```",
  "    https://x.invalid/indented.png",
  "- https://x.invalid/listed.png",
  "> https://x.invalid/quoted.png",
  "<!--\nhttps://x.invalid/comment.png\n-->",
  "`code\nhttps://x.invalid/span.png\n`",
  "text\nhttps://x.invalid/soft.png\nmore",
  "![alt](https://x.invalid/explicit.png)",
  "https://x.invalid/report?file=demo.png",
  "https://x.invalid/shot.avif",
];
const media = (body) => {
  const found = [];
  for (const segment of splitPullRequestBody(body, () => [])) {
    if (segment.kind === "attachment" && segment.media !== "video") {
      found.push({ url: segment.url, media: segment.media, label: segment.label ?? "" });
    }
  }
  return found;
};

mkdirSync(new URL("./expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("./expected/pull_media.json", import.meta.url),
  `${JSON.stringify(
    {
      media: addresses.map((address) => ({ address, fetch: mediaUrl(address) })),
      raw: raws,
      previewed: paths.map((path) => ({ path, yes: previews.isWorkspaceImagePreviewPath(path) })),
      split: bodies.map((body) => ({ body, media: media(body) })),
    },
    null,
    1,
  )}\n`,
);
rmSync(host, { recursive: true });

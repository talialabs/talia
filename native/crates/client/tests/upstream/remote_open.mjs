// Writes expected/remote_open.json: the links the web app's "Open in" makes for an editor over SSH,
// and whom it makes them for. Needs `. scripts/upstream-env.sh`, then `node remote_open.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const show = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });
const between = (text, from, to) => {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`not found: ${from}`);
  return text.slice(start, end);
};
const contract = show("packages/contracts/src/editor.ts");
const web = show("apps/web/src/remoteOpen.ts");
const source = [
  between(contract, "type EditorDefinition", "export const EditorId"),
  between(contract, "const remoteSchemeOf", "export const REMOTE_CAPABLE_EDITOR_IDS"),
  between(contract, "export const remoteSchemeForEditor", "// `goto` editors"),
  between(contract, "export const buildRemoteOpenUrl", "export const RemoteOpenTargetKind"),
  // A route's profile is given as it is; which hosts are this computer is not asked here.
  "const Option = { getOrNull: (value: any) => value };",
  "const isLoopbackHostname = (_: string) => false;",
  "const isDesktopLocalConnectionTarget = (_: any) => false;",
  between(web, "const LOCAL_EXEC", "function remoteOpenStatesEqual"),
].join("\n");
const folder = mkdtempSync(join(tmpdir(), "talia-remote-open-"));
writeFileSync(join(folder, "open.ts"), source);
const { buildRemoteOpenUrl, resolveRemoteOpenState } = await import(join(folder, "open.ts"));
rmSync(folder, { recursive: true });

const urls = [];
const add = (editor, host, username, path, isFile) => {
  const url = buildRemoteOpenUrl({
    editor,
    host,
    ...(username === null ? {} : { username }),
    absolutePath: path,
    isFile,
  });
  urls.push({ editor, host, username, path, isFile, url: url ?? null });
};
const paths = [
  "/home/sam/code/lighthouse",
  "/srv/a b/#1?x=%41&y+z/ünï'(!)*~;,@:$[]",
  "/srv/back\\slash/two\ttabs",
  "C:\\work\\a b",
  "c:/x",
  "D:\\x",
  "relative/path",
  "/",
];
const editors = ["cursor", "vscode", "vscode-insiders", "vscodium", "zed", "idea", "webstorm"];
for (const editor of editors) for (const path of paths) add(editor, "tower", null, path, false);
for (const editor of ["aqua", "clion", "datagrip", "dataspell", "goland", "phpstorm", "pycharm"])
  add(editor, "tower", "sam", paths[0], false);
for (const editor of ["rider", "rubymine", "rustrover"]) add(editor, "tower", null, paths[0], true);
for (const editor of ["trae", "kiro", "antigravity", "devin", "file-manager", "nvim"])
  add(editor, "tower", null, paths[0], false);
const hosts = [
  ["tower.tail1234.ts.net", "sam"],
  ["tower.local", null],
  ["tower", "a+b"],
  ["to+wer", null],
  ["fe80::1%eth0", "sam@corp"],
  ["tower", "o'neil \"q\"".replaceAll(" ", "")],
  ["tower/?#&=", "s:p"],
  ["türm", "sám"],
];
for (const [host, username] of hosts)
  for (const editor of ["vscode", "zed", "idea"]) add(editor, host, username, paths[0], true);

const hostCases = [];
const reach = (alias, username, advertised) => {
  const state = resolveRemoteOpenState({
    target: { _tag: "BearerConnectionTarget", environmentId: "far", httpBaseUrl: "http://far" },
    routes: alias === null ? [] : [{ profile: { _tag: "SshConnectionProfile", target: { alias, username } } }],
    remoteOpenTargets: advertised,
    isDesktopRenderer: true,
    hostEnvironmentId: "near",
  });
  hostCases.push({ alias, username, advertised, state });
};
for (const alias of ["tower", "sam@tower", "a@b@tower"])
  for (const username of [null, "kim", "  ", " kim "]) reach(alias, username, []);
const tailscale = { kind: "tailscale", host: "tower.tail1234.ts.net", username: "sam" };
const mdns = { kind: "mdns", host: "tower.local" };
reach(null, null, [tailscale, mdns]);
reach(null, null, [mdns]);
reach(null, null, []);
reach(null, null, undefined);
reach("tower", null, [tailscale]);

writeFileSync(
  new URL("./expected/remote_open.json", import.meta.url),
  `${JSON.stringify({ urls, hosts: hostCases }, null, 1)}\n`,
);

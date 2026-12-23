// Writes expected/ssh.json: what upstream's own code answers for made-up `.ssh` folders
// (`discoverSshHosts`, `packages/ssh/src/config.ts`) and for what is typed into the dialog
// (`parseManualDesktopSshTarget`).
// Needs `. scripts/upstream-env.sh`, then `node ssh.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });

const scratch = mkdtempSync(join(tmpdir(), "talia-ssh-oracle-"));
symlinkSync(join(process.env.TALIA_UPSTREAM, "packages/ssh/node_modules"), join(scratch, "node_modules"));
writeFileSync(join(scratch, "package.json"), '{"type":"module"}');
for (const name of ["config.ts", "errors.ts"]) {
  writeFileSync(join(scratch, name), source(`packages/ssh/src/${name}`));
}

// One top-level declaration: from its line to the first closing brace in the first column.
const declaration = (text, start) => {
  const lines = text.split("\n");
  const from = lines.findIndex((line) => line.replace(/^export /, "").startsWith(start));
  if (from < 0) throw new Error(`no ${start}`);
  let to = from + 1;
  while (lines[to] !== "}") to += 1;
  return lines.slice(from, to + 1).join("\n");
};
const logic = source("apps/web/src/components/settings/ConnectionsSettings.logic.ts");
writeFileSync(
  join(scratch, "typed.ts"),
  [
    "const msg = (text) => text;",
    "const mSource = (text) => text;",
    declaration(logic, "function decodeSshUriUsername"),
    declaration(logic, "export function parseManualDesktopSshTarget".replace("export ", "")),
  ].join("\n"),
);

const { discoverSshHosts } = await import(join(scratch, "config.ts"));
const { parseManualDesktopSshTarget } = await import(join(scratch, "typed.ts"));
const Effect = await import(join(scratch, "node_modules/effect/dist/Effect.js"));
const NodeServices = await import(join(scratch, "node_modules/@effect/platform-node/dist/NodeServices.js"));

const folders = [
  {},
  { config: "Host devbox\n  HostName 10.0.0.2\n  Port 2222\nHost build\n" },
  { config: "Host a b *.example !c\nHostName %h.example\n\nHost *\n  Port 2200\n" },
  { config: 'host="quoted name" plain # a comment\n  hostname = real.example\n' },
  { config: "Host x\n HostName %p.example\nHost y\n HostName ${HOME}\nHost z\n HostName 'open\n" },
  { config: "Match host foo\n  HostName m.example\nHost foo\n  HostName f.example\n" },
  { config: "Include more\nHost last\n", more: "Host included\n  HostName inc.example\n" },
  { config: "Include parts/*.conf\n", "parts/b.conf": "Host bee\n", "parts/a.conf": "Host ay\n" },
  { config: "Include parts/?.conf\n", "parts/b.conf": "Host bee\n", "parts/.a.conf": "Host no\n" },
  { config: "Include ~/.ssh/more ~/.ssh/more\n", more: "Host once\n" },
  { config: "Include %d/x\nHost after\n HostName a.example\n Port 7\n" },
  { config: "Include ~other/x\nHost after\n HostName a.example\n", known_hosts: "after k\na.example k\n" },
  { config: "Host a\n Include gone\n HostName a.example\n" },
  {
    known_hosts: [
      "# comment",
      "plain.example ssh-ed25519 AAAA",
      "[ported.example]:2022 ssh-ed25519 AAAA",
      "one.example,192.0.2.1 ssh-rsa AAAA",
      "@cert-authority ca.example ssh-rsa AAAA",
      "@revoked gone.example ssh-rsa AAAA",
      "|1|abc|def ssh-rsa AAAA",
      "*.wild.example ssh-rsa AAAA",
      "fe80::1 ssh-rsa AAAA",
      "[fe80::2]:22 ssh-rsa AAAA",
      "host:99 ssh-rsa AAAA",
      "Zulu k",
      "alpha k",
      "_under k",
    ].join("\n"),
  },
  {
    config: "Host devbox\n HostName box.example\n Port 2222\nHost plain.example\n",
    known_hosts: "box.example k\n[box.example]:2222 k\n[box.example]:22 k\nDEVBOX k\nplain.example k\n[plain.example]:22 k\n",
  },
  { config: "Host p\n Port nonsense\n HostName p.example\n", known_hosts: "[p.example]:4 k\n" },
  { config: "Host Beta\nHost alpha\nHost _x\nHost 10\nHost 9\n" },
];

const hosts = [];
for (const files of folders) {
  const home = mkdtempSync(join(scratch, "home-"));
  for (const [name, text] of Object.entries(files)) {
    const path = join(home, ".ssh", name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text);
  }
  const found = await Effect.runPromise(
    discoverSshHosts({ homeDir: home }).pipe(Effect.provide(NodeServices.layer)),
  );
  hosts.push({ files, found });
}

const inputs = [
  ["", "", ""],
  ["  devbox  ", "", ""],
  ["me@devbox", "", ""],
  ["me@devbox", "you", ""],
  ["devbox:2222", "", ""],
  ["devbox:2222", "", "23"],
  ["devbox", "", "0"],
  ["devbox", "", "65536"],
  ["devbox", "", "2x"],
  ["devbox:0", "", ""],
  ["devbox:99999999999999999999999", "", ""],
  ["[::1]:22", "", ""],
  ["[fe80::2]", "", ""],
  ["fe80::2", "", ""],
  ["ssh://a%40b@host.example:22/", "", ""],
  ["SSH://a%zz@host.example", "", ""],
  ["a@b@host", "", ""],
  ["@host", "", ""],
  ["me@", "", ""],
  [":22", "", ""],
];
const typed = inputs.map(([host, username, port]) => {
  try {
    return { host, username, port, target: parseManualDesktopSshTarget({ host, username, port }) };
  } catch (error) {
    return { host, username, port, error: error.message };
  }
});

rmSync(scratch, { recursive: true });
writeFileSync(
  new URL("expected/ssh.json", import.meta.url),
  `${JSON.stringify({ hosts, typed }, null, 1)}\n`,
);

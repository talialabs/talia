// What upstream tells a viewer of a machine that is not set up for the browser:
// the message, the close code and reason, and the error's own text.
import { readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import * as path from "node:path";
import { load, upstream } from "./resolve.ts";

const { Schema } = await load("apps/server/node_modules/effect/dist/index.js");
const contracts = await load("packages/contracts/src/preview.ts");
const host = await load("apps/server/src/preview/PreviewBrowserHost.ts");

// The route keeps these two to itself, so they are taken from its source.
const source = readFileSync(
  path.join(upstream, "apps/server/src/preview/ServerBrowserStream.ts"),
  "utf8",
);
const piece = (from: RegExp) => {
  const found = source.match(from);
  if (found === null) throw new Error(`${from} is not in ServerBrowserStream.ts`);
  return found[0];
};
const closeReason = new Function(
  "Schema",
  "PreviewStreamHostSetup",
  stripTypeScriptTypes(
    [
      piece(/^const encodeHostSetup = .*$/m),
      piece(/^const closeReason = [\s\S]*?\n};$/m),
    ].join("\n"),
  ) + "\nreturn closeReason;",
)(Schema, contracts.PreviewStreamHostSetup);
const encodeJson = Schema.encodeSync(Schema.fromJsonString(Schema.Unknown));

const libraries = ["libnss3.so", "libgbm.so.1"];
const commands = [
  "sudo talia browser setup",
  'sudo env "PATH=$PATH" talia browser setup --base-dir /srv/data',
  "sudo /home/someone/.local/bin/talia browser setup",
  // Reasons of 123 and 124 bytes, and one that is over only in bytes.
  "x".repeat(123 - '{"need":"sandbox","command":""}'.length),
  "x".repeat(124 - '{"need":"sandbox","command":""}'.length),
  "é".repeat(50),
  "sudo /opt/talia browser setup --base-dir '/srv/a folder/whose name goes on and on/and on/and on'",
];
const cases = commands.flatMap((command) =>
  (["sandbox", "libraries"] as const).map((need) => ({
    need,
    command,
    message: encodeJson({ type: "hostSetup", need, command }),
    reason: closeReason({ need, command }),
    error:
      need === "sandbox"
        ? new host.PreviewBrowserSandboxError({ setupCommand: command }).message
        : new host.PreviewBrowserLibrariesError({ setupCommand: command, libraries }).message,
  })),
);

writeFileSync(
  path.join(process.argv[2]!, "host_setup.json"),
  JSON.stringify(
    { code: contracts.PREVIEW_STREAM_HOST_SETUP_CLOSE_CODE, libraries, cases },
    null,
    2,
  ) + "\n",
);

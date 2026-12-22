// Records what upstream's server answers to `sourceControl.cloneRepository`
// and `sourceControl.lookupRepository` where nothing has to leave the machine:
// a clone of a repository on its disk, and what it refuses.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { createRoot, createSandbox, removeRoot, withServer } from "./sandbox.mjs";

const here = dirname(fileURLToPath(import.meta.url));

// `{dir}` stands for the folder of the case, which holds `source` (a
// repository), `full` (a folder with a file) and `file` (a file).
const CASES = [
  { name: "a clone", method: "clone", input: { remoteUrl: "{dir}/source", destinationPath: "{dir}/made/here" } },
  { name: "into a folder that is not empty", method: "clone", input: { remoteUrl: "{dir}/source", destinationPath: "{dir}/full" } },
  { name: "onto a file", method: "clone", input: { remoteUrl: "{dir}/source", destinationPath: "{dir}/file" } },
  { name: "nothing to clone", method: "clone", input: { destinationPath: "{dir}/none" } },
  { name: "no such repository", method: "clone", input: { remoteUrl: "{dir}/nowhere", destinationPath: "{dir}/from-nowhere" } },
  { name: "no provider chosen", method: "clone", input: { provider: "unknown", repository: "a/b", destinationPath: "{dir}/x" } },
  { name: "looked up without a provider", method: "lookup", input: { provider: "unknown", repository: "a/b" } },
];

const fill = (value, dir) => JSON.parse(JSON.stringify(value).replaceAll("{dir}", dir));

const root = createRoot();
const recorded = [];
try {
  const sandbox = createSandbox(root, "a");
  const dir = join(sandbox.dir, "cases");
  mkdirSync(join(dir, "full"), { recursive: true });
  writeFileSync(join(dir, "full", "kept"), "x\n");
  writeFileSync(join(dir, "file"), "x\n");
  execFileSync("git", ["clone", "--quiet", "--bare", sandbox.project, join(dir, "source")], { env: sandbox.env });
  await withServer(sandbox, async (client) => {
    for (const test of CASES) {
      const method = test.method === "clone" ? "sourceControl.cloneRepository" : "sourceControl.lookupRepository";
      const { exit, clientError } = await client.call(method, fill(test.input, dir), { timeoutMs: 60_000 });
      if (!exit) throw new Error(`${test.name}: ${clientError}`);
      let answer;
      if (exit._tag === "Success") answer = { ok: exit.value };
      else {
        const [{ error, defect }] = exit.cause;
        const { cause, ...said } = error ?? { defect };
        answer = { error: said };
      }
      recorded.push({ ...test, answer: JSON.parse(JSON.stringify(answer).replaceAll(dir, "{dir}")) });
      console.log(`${test.name}: ${exit._tag}`);
    }
  });
} finally {
  removeRoot(root);
}
writeFileSync(join(here, "expected", "clone.json"), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);

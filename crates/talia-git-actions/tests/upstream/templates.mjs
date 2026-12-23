// Which template upstream's providers take from a commit, for the layouts
// below, into ../templates.json (`template.rs` replays it). See templates.sh.
//
// A case is the files and the links of its one commit. `long` stands for a text
// of that many letters.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const server = join(upstream, "apps/server");
const requireFromServer = createRequire(join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);
const importFile = (path) => import(pathToFileURL(join(upstream, path)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const Option = await importPackage("effect/Option");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const GitVcsDriver = await importFile("apps/server/src/vcs/GitVcsDriver.ts");
const ServerConfig = await importFile("apps/server/src/config.ts");
const detectors = {
  github: await importFile("packages/source-control-github/src/server/gitHubChangeRequestTemplate.ts"),
  gitlab: await importFile("packages/source-control-gitlab/src/server/gitLabChangeRequestTemplate.ts"),
  "azure-devops": await importFile("packages/source-control-azure-devops/src/server/azureDevOpsChangeRequestTemplate.ts"),
  forgejo: await importFile("packages/source-control-forgejo/src/server/forgejoChangeRequestTemplate.ts"),
};

const GITLAB = ".gitlab/merge_request_templates/default.md";
const GITHUB = ".github/pull_request_template.md";
const cases = [
  { name: "both", files: { [GITLAB]: "\n## GitLab's\n\n", [GITHUB]: "## GitHub's\n" } },
  { name: "name in other letters", files: { ".gitlab/merge_request_templates/Default.MD": "Mine" } },
  { name: "folder in other letters", files: { ".GitLab/merge_request_templates/default.md": "No" } },
  { name: "another name", files: { ".gitlab/merge_request_templates/bug.md": "No" } },
  { name: "deeper", files: { ".gitlab/merge_request_templates/more/default.md": "No" } },
  { name: "github's alone", files: { [GITHUB]: "## GitHub's" } },
  { name: "empty", files: { [GITLAB]: " \n\n" } },
  { name: "a link", files: { "other.md": "No" }, links: { [GITLAB]: "../../other.md" } },
  { name: "too long", files: { [GITLAB]: { long: 9000 } } },
  { name: "azure's places", files: { ".azuredevops/pull_request_template.md": "## Azure's", ".vsts/pull_request_template.md": "No", "docs/pull_request_template.md": "No" } },
  { name: "azure's in other letters", files: { ".AzureDevOps/Pull_Request_Template.TXT": "Mine" } },
  { name: "an empty one passed over", files: { ".vsts/pull_request_template.md": " \n", "pull_request_template.md": "Root" } },
  { name: "docs before the root", files: { "docs/pull_request_template.txt": "Docs", "pull_request_template.txt": "No" } },
  { name: "one of another name", files: { ".azuredevops/pull_request_template/bug.md": "No", ".azuredevops/other.md": "No" } },
  { name: "azure's too long", files: { "pull_request_template.md": { long: 9000 } } },
  { name: "forgejo's order", files: { ".forgejo/pull_request_template.md": "Lower", ".forgejo/PULL_REQUEST_TEMPLATE.md": "Upper", ".gitea/pull_request_template.md": "No", [GITHUB]: "No" } },
  { name: "gitea's before github's", files: { ".gitea/PULL_REQUEST_TEMPLATE.md": " \n", ".gitea/pull_request_template.md": "Gitea's", [GITHUB]: "No" } },
  { name: "forgejo takes no other letters", files: { ".forgejo/Pull_Request_Template.md": "No", "docs/pull_request_template.md": "Docs" } },
];

const git = (cwd, ...args) =>
  execFileSync("git", args, {
    cwd,
    env: {
      PATH: process.env.PATH,
      HOME: cwd,
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_AUTHOR_NAME: "A",
      GIT_AUTHOR_EMAIL: "a@localhost",
      GIT_COMMITTER_NAME: "A",
      GIT_COMMITTER_EMAIL: "a@localhost",
    },
  });

const top = mkdtempSync(join(tmpdir(), "talia-templates-"));
const recorded = [];
try {
  const runtime = ManagedRuntime.make(
    GitVcsDriver.layer.pipe(
      Layer.provideMerge(ServerConfig.layerTest(top, join(top, "state"))),
      Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  );
  const driver = await runtime.runPromise(
    Effect.gen(function* () {
      return yield* GitVcsDriver.GitVcsDriver;
    }),
  );
  for (const [at, test] of cases.entries()) {
    const repo = join(top, `repo-${at}`);
    mkdirSync(repo);
    git(repo, "init", "-q");
    const made = (path) => {
      mkdirSync(dirname(join(repo, path)), { recursive: true });
      return join(repo, path);
    };
    for (const [path, content] of Object.entries(test.files)) {
      writeFileSync(made(path), typeof content === "string" ? content : "x".repeat(content.long));
    }
    for (const [path, target] of Object.entries(test.links ?? {})) symlinkSync(target, made(path));
    git(repo, "add", "-A");
    git(repo, "commit", "-qm", "Start");
    const takes = {};
    for (const [provider, detector] of Object.entries(detectors)) {
      const found = await runtime.runPromise(detector.detect(repo, "HEAD", driver.execute));
      takes[provider] = Option.getOrNull(found);
    }
    recorded.push({ ...test, takes });
  }
  await runtime.dispose();
} finally {
  rmSync(top, { recursive: true, force: true });
}
writeFileSync(join(import.meta.dirname, "../templates.json"), `${JSON.stringify(recorded, null, 1)}\n`);
console.log(`${recorded.length} layouts`);

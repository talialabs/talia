// Writes expected/new_project.json: what the web app's own code says of a new project's folder, of
// the code hosts and of what a server can clone from and publish to. Needs
// `. scripts/upstream-env.sh`, then `node new_project.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const changed = execFileSync("git", ["-C", upstream, "diff", "--name-only", "HEAD", WEB, "--",
  "packages/client-runtime/src/operations/projects.ts", "packages/shared/src/path.ts",
  "packages/source-control-*/src/shared", "packages/source-control-definitions/src"]).toString().trim();
if (changed) throw new Error(`differs from the web commit: ${changed}`);
const load = (path) => import(join(upstream, path));
// The web app writes its sentences through this.
await load("packages/shared/src/testing/i18n.ts");
const projects = await load("packages/client-runtime/src/operations/projects.ts");
const { sourceControlClients } = await load("packages/client-runtime/src/sourceControlClients.ts");
const { newProjectFolderName } = await load("packages/shared/src/path.ts");

const folders = ["Lamp", "  The Lamp Room!  ", "Éclair été", "Straße Øst", "Æble-grød", "Łódź", "e\u0301cole",
  "con", "COM1", "lpt0", "---", "日本", "a".repeat(63) + " b", "v2.0_final", "Ŧest ŋ", "naïve / façade"]
  .map((name) => ({ name, folder: newProjectFolderName(name) }));
const incomplete = ["a/", "acme//", "acme", "acme/lamp", " acme/ ", "-a/", "a_b/", "a.b/", "/", "a".repeat(40) + "/"]
  .map((typed) => ({ typed, incomplete: projects.githubIncompleteOwnerRepositoryMessage("github", typed) !== null }));
const hosts = sourceControlClients.definitions.map((one) => ({
  kind: one.kind, label: one.label, picker: one.pickerLabel, hint: one.repositoryPathHint,
  https: one.defaultCloneTransport === "https",
}));

const option = (value) => (value === null ? { _tag: "None" } : { _tag: "Some", value });
const provider = (kind, status, auth, account) => ({
  kind, label: kind, status, installHint: `Install ${kind}`,
  auth: { status: auth, account: option(account), detail: option(null) },
});
// The web app's code reads decoded values: an Option is a tagged object there as on the wire.
const decoded = async (discovery) => {
  const Option = await load("node_modules/effect/dist/Option.js").catch(() => null)
    ?? await import(join(upstream, "packages/client-runtime/node_modules/effect/dist/Option.js"));
  const read = (value) => (value._tag === "Some" ? Option.some(value.value) : Option.none());
  return {
    sourceControlProviders: discovery.sourceControlProviders.map((one) => ({
      ...one, auth: { ...one.auth, account: read(one.auth.account), detail: read(one.auth.detail) },
    })),
  };
};
const every = Object.fromEntries(hosts.map((one) => [one.kind, true]));
const servers = [];
for (const [offered, providers] of [
  [undefined, []],
  [undefined, [provider("github", "available", "authenticated", "keeper")]],
  [undefined, [provider("github", "available", "unknown", null)]],
  [undefined, [provider("github", "missing", "unknown", null)]],
  [every, hosts.map((one) => provider(one.kind, "available", "authenticated", "keeper"))],
  [every, hosts.map((one) => provider(one.kind, "available", "unknown", null))],
  [{ github: false, gitlab: true }, [provider("gitlab", "available", "unauthenticated", null)]],
  [every, [provider("gitlab", "available", "authenticated", "keeper"), provider("bitbucket", "available", "unknown", null)]],
]) {
  const discovery = { sourceControlProviders: providers };
  const read = await decoded(discovery);
  const readiness = projects.buildAddProjectRemoteSourceReadiness(read);
  servers.push({
    discovery,
    settings: offered === undefined ? {} : { offeredSourceControlProviders: offered },
    sources: projects.sortAddProjectProviderSources(readiness, offered)
      .map((kind) => ({ kind, ready: readiness(kind).ready })),
    targets: projects.getNewProjectPublishTargets(read, offered).map((target) => ({
      kind: target.definition.kind, repository: projects.getNewProjectRepository(target, "/srv/new/lamp"),
    })),
  });
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/new_project.json", import.meta.url),
  JSON.stringify({ folders, incomplete, hosts, servers }, null, 1) + "\n");

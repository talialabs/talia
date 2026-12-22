// What upstream streams for repository identities, into
// tests/fixtures/identities.json: its own functions over made-up projects.
//
//   . scripts/upstream-env.sh
//   node crates/talia-shell/upstream/identities.mjs
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { Effect, load, run, Stream } from "./lib.mjs";

const ShellStream = await load("src/orchestration-v2/ShellStream.ts");

const at = "2026-01-01T00:00:00.000Z";
const identity = (name) => ({
  canonicalKey: `github.com/acme/${name}`,
  locator: {
    source: "git-remote",
    remoteName: "origin",
    remoteUrl: `https://github.com/acme/${name}.git`,
  },
  rootPath: `/work/${name}`,
  displayName: `acme/${name}`,
  provider: "github",
  owner: "acme",
  name,
  origin: {
    canonicalKey: `github.com/me/${name}`,
    remoteUrl: `https://github.com/me/${name}.git`,
    displayName: `me/${name}`,
  },
});
const project = (name, repositoryIdentity) => ({
  id: `project:${name}`,
  title: name,
  workspaceRoot: `/work/${name}`,
  repositoryIdentity,
  defaultModelSelection: null,
  scripts: [],
  createdAt: at,
  updatedAt: at,
});

// One with a repository, one looked up and without, one not looked up yet.
const projects = [
  project("known", identity("known")),
  project("none", null),
  project("unasked", null),
];
const resolved = ["/work/known", "/work/none"];
const snapshot = {
  schemaVersion: 2,
  snapshotSequence: 7,
  projects,
  threads: [],
  archivedThreads: [],
};
const digest = ShellStream.projectIdentitiesDigest(projects);
const resume = (knownProjectIdentities) =>
  ShellStream.shellStreamItemsFromResumeSnapshot({
    snapshot,
    resolvedRepositoryIdentityRoots: ShellStream.resumeIdentityRoots({
      projects,
      resolvedRepositoryIdentityRoots: resolved,
      knownProjectIdentities,
    }),
  });

const later = [projects[0], projects[1], project("unasked", identity("unasked"))];
const initial = ShellStream.shellStreamItemsFromInitialSnapshot({
  snapshot,
  resolvedRepositoryIdentityRoots: resolved,
});
const refresh = ShellStream.shellStreamItemFromEnrichmentRefresh({
  snapshot: { ...snapshot, projects: later },
  changes: [{ workspaceRoot: "/work/unasked" }],
});
const updated = { kind: "project.updated", sequence: 8, project: projects[1] };

// Which of these a subscriber is sent.
const offered = [...initial, refresh, refresh, updated, refresh];
const kept = await run(
  Stream.fromIterable(offered).pipe(
    ShellStream.dedupeShellEnrichment,
    Stream.runCollect,
    Effect.map((items) => Array.from(items, (item) => offered.indexOf(item))),
  ),
);
// `indexOf` finds the first of the same object.
const sent = kept.map((index) => offered[index]);

const recorded = {
  projects,
  resolved,
  later,
  digest,
  initial,
  resume: resume(undefined),
  resumeKnown: resume(digest),
  refresh,
  updated,
  sent,
};
const fixtures = NodePath.join(import.meta.dirname, "../tests/fixtures/identities.json");
NodeFS.writeFileSync(fixtures, `${JSON.stringify(recorded, null, 1)}\n`);
console.log(sent.map((item) => item.kind).join(" "));

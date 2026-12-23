// Writes expected/groups.json: how the web app groups the made-up projects of two servers
// (`buildProjectGroups`, by its default rule and by others), run from the web app's own code. Needs
// `. scripts/upstream-env.sh`, then `node groups.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withPackages } from "./web.mjs";

/** A checkout's repository as a server says it. */
const repo = (name, rootPath, rest = {}) => ({
  canonicalKey: `github.com/acme/${name}`,
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: `git@github.com:acme/${name}.git` },
  displayName: `acme/${name}`,
  owner: "acme",
  name,
  ...(rootPath === null ? {} : { rootPath }),
  ...rest,
});

const project = (id, title, workspaceRoot, repositoryIdentity = null, rest = {}) => ({
  id,
  title,
  workspaceRoot,
  repositoryIdentity,
  updatedAt: "2026-12-20T10:00:00.000Z",
  createdAt: "2026-12-20T09:00:00.000Z",
  ...rest,
});

const at = (hour) => ({ updatedAt: `2026-12-20T${hour}:00:00.000Z` });

const CASES = {
  "one repository under two folder names": {
    "env-a": [project("p1", "lantern", "/a/lantern", repo("lantern", "/a/lantern"))],
    "env-b": [project("p1", "lantern-main", "/b/lantern-main", repo("lantern", "/b/lantern-main"))],
  },
  "a shared title that is not the repository's name": {
    "env-a": [project("p1", "The lamp", "/a/x", repo("lantern", "/a/x"))],
    "env-b": [project("p2", "The lamp", "/b/y", repo("lantern", "/b/y"))],
  },
  "a shared title that is the repository's name": {
    "env-a": [project("p1", "lantern", "/a/lantern", repo("lantern", "/a/lantern"))],
    "env-b": [project("p2", "lantern", "/b/lantern", repo("lantern", "/b/lantern"))],
  },
  "the shared name, renamed to it": {
    "env-a": [project("p1", "lantern", "/a/l", repo("lantern", "/a/l"), { hasCustomTitle: true })],
    "env-b": [project("p2", "lantern", "/b/l", repo("lantern", "/b/l"))],
  },
  "renamed on one server": {
    "env-a": [project("p1", "lantern", "/a/lantern", repo("lantern", "/a/lantern"))],
    "env-b": [project("p2", "Night light", "/b/l", repo("lantern", "/b/l"), { hasCustomTitle: true })],
  },
  "renamed differently on both": {
    "env-a": [project("p1", "Day light", "/a/l", repo("lantern", "/a/l"), { hasCustomTitle: true })],
    "env-b": [project("p2", "Night light", "/b/l", repo("lantern", "/b/l"), { hasCustomTitle: true })],
  },
  "a folder of the repository, renamed": {
    "env-a": [
      project("root", "lantern", "/a/lantern", repo("lantern", "/a/lantern")),
      project("web", "Web part", "/a/lantern/web", repo("lantern", "/a/lantern"), { hasCustomTitle: true }),
    ],
    "env-b": [project("p2", "lantern", "/b/lantern", repo("lantern", "/b/lantern"))],
  },
  "only folders of the repository": {
    "env-a": [project("web", "web", "/a/lantern/web", repo("lantern", "/a/lantern"))],
    "env-b": [project("docs", "docs", "/b/lantern/docs/", repo("lantern", "/b/lantern"))],
  },
  "the top of the repository stands for it": {
    "env-a": [
      project("web", "web", "/a/lantern/web", repo("lantern", "/a/lantern", { displayName: undefined })),
      project("root", "top", "/a/lantern", repo("lantern", "/a/lantern", { displayName: undefined })),
    ],
    "env-b": [],
  },
  "a fork goes with what it was forked from": {
    "env-a": [project("p1", "lantern", "/a/lantern", repo("lantern", "/a/lantern"))],
    "env-b": [
      project(
        "p2",
        "my-lantern",
        "/b/my-lantern",
        repo("my-lantern", "/b/my-lantern", {
          origin: { canonicalKey: "github.com/acme/lantern", displayName: "acme/lantern" },
        }),
      ),
    ],
  },
  "no repository, the same folder on both": {
    "env-a": [project("p1", "notes", "/home/notes")],
    "env-b": [project("p1", "notes", "/home/notes")],
  },
  "a Windows folder written two ways": {
    "env-a": [
      project("old", "one", "C:\\Work\\Lantern\\", repo("lantern", "c:/work/lantern"), at("09")),
      project("new", "two", "c:/work/lantern", null, at("11")),
    ],
    "env-b": [project("p2", "three", "\\\\host\\share\\lantern", repo("lantern", "//host/share/lantern"))],
  },
  "other repositories stay apart": {
    "env-a": [
      project("p1", "lantern", "/a/lantern", repo("lantern", null)),
      project("p2", "kettle", "/a/kettle", repo("kettle", "/a/kettle")),
    ],
    "env-b": [project("p3", "teapot", "/b/teapot", repo("teapot", "/b/teapot"))],
  },
};

// The other grouping rules, over the cases where folders of a repository meet.
const RULED = [
  "one repository under two folder names",
  "a folder of the repository, renamed",
  "only folders of the repository",
  "the top of the repository stands for it",
  "a Windows folder written two ways",
  "no repository, the same folder on both",
  "the same folder of the repository on both",
];

CASES["the same folder of the repository on both"] = {
  "env-a": [project("web", "web", "/a/lantern/web", repo("lantern", "/a/lantern"))],
  "env-b": [
    project("web", "web", "/b/lantern/web", repo("lantern", "/b/lantern")),
    project("root", "lantern", "/b/lantern", repo("lantern", "/b/lantern")),
  ],
};

const RULES = [
  { sidebarProjectGroupingMode: "repository_path", sidebarProjectGroupingOverrides: {} },
  { sidebarProjectGroupingMode: "separate", sidebarProjectGroupingOverrides: {} },
  {
    sidebarProjectGroupingMode: "repository",
    sidebarProjectGroupingOverrides: {
      "env-a:/a/lantern": "separate",
      "env-a:/a/lantern/web": "repository_path",
      "env-b:/b/lantern-main": "separate",
    },
  },
  {
    sidebarProjectGroupingMode: "separate",
    sidebarProjectGroupingOverrides: {
      "env-a:/a/lantern": "repository",
      "env-b:/b/lantern": "repository",
      "env-a:c:\\work\\lantern": "repository",
    },
  },
];

const DEFAULT = { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} };

await withPackages(async (dir) => {
  const program = join(dir, "packages/client-runtime/program.mjs");
  writeFileSync(
    program,
    `
import {
  buildProjectGroups,
  isSubfolderOfRepositoryGroup,
} from "./src/state/projectGrouping.ts";

export const group = (servers, preferred, settings) => {
  const projects = Object.entries(servers).flatMap(([environmentId, list]) =>
    list.map((one) => ({ ...one, environmentId })));
  const named = (one) => one.environmentId + " " + one.id;
  return buildProjectGroups({
    projects,
    settings,
    preferredEnvironmentId: preferred,
  }).map((group) => ({
    label: group.label,
    representative: named(group.representative),
    // What a row calls its project, as the sidebar does.
    members: group.memberProjectRefs.map((ref) => {
      const project = projects.find(
        (one) => one.environmentId === ref.environmentId && one.id === ref.projectId);
      return {
        project: named(project),
        title: isSubfolderOfRepositoryGroup(group.key, project) ? project.title : group.label,
      };
    }),
  }));
};
`,
  );
  const { group } = await import(program);
  const answer = (name, preferred, settings) => ({
    name,
    preferred,
    settings,
    // As the server writes it: what is not there is left out.
    servers: JSON.parse(JSON.stringify(CASES[name])),
    expected: group(CASES[name], preferred, settings),
  });
  const answers = [
    ...Object.keys(CASES).flatMap((name) =>
      ["env-a", "env-b"].map((preferred) => answer(name, preferred, DEFAULT)),
    ),
    ...RULED.flatMap((name) => RULES.map((settings) => answer(name, "env-a", settings))),
  ];
  writeFileSync(new URL("expected/groups.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
  for (const one of answers) console.log(one.name, one.preferred, JSON.stringify(one.expected.map((g) => [g.label, g.representative])));
});

// `assets.createUrl` of a `project-favicon` over trees/favicon.json.

export const faviconProjects = [
  "none", "usual", "order", "folder", "declared", "route", "below", "escaped", "remote", "t3",
  "t3bad", "fallback", "named", "gone", "outsider", "wrong", "leaving", "disguised", "mac",
  "tiny", "broken", "locked", "vanished",
];

/** The icons some projects name themselves. */
export const faviconNames = {
  named: "brand/own.webp",
  gone: "brand/missing.png",
  outsider: "<root>/favicon/elsewhere/shared.png",
  wrong: "notes.txt",
};

const create = (projectId, extra) => ({
  commandId: `command:${extra.type}:${projectId}`,
  projectId: `project:${projectId}`,
  ...extra,
});

export const faviconSetup = [
  ...faviconProjects.map((name) => [
    "projects.mutate",
    create(name, { type: "project.create", title: name, workspaceRoot: `<root>/favicon/${name}` }),
  ]),
  ...Object.entries(faviconNames).map(([name, faviconPath]) => [
    "projects.mutate",
    create(name, { type: "project.update", faviconPath }),
  ]),
  ["rm", "<root>/favicon/vanished"],
];

export const faviconCases = [
  ...faviconProjects,
  "elsewhere",
  "nowhere",
].map((name) => [name, { resource: { _tag: "project-favicon", cwd: `<root>/favicon/${name}` } }]);

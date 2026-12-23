// Writes expected/folders.json: which project folders the web app's "boring sidebar" has, in which
// order, what each shows, and what opening, closing and moving them keeps, on made-up projects and
// threads of two servers, run from the web app's own code. Needs `. scripts/upstream-env.sh`, then
// `node folders.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { source, withPackages } from "./web.mjs";

const NOW = "2026-12-23T12:00:00.000Z";
const WORLDS = 80;
const at = (minute) => `2026-12-21T10:${String(minute).padStart(2, "0")}:00.000Z`;

const slice = (path, from, to) => {
  const text = source(path);
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`${path} has changed: ${from}`);
  return text.slice(start, end);
};

const TITLES = ["lantern", "Lantern", "kettle", "\u00c9clair", "eclair", "notes 10", "notes 9", "Zebra", "attic"];

/** What every thread says that it does not say itself. */
const THREAD = {
  createdBy: "user",
  creationSource: "web",
  providerInstanceId: "claudeAgent",
  modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  forkedFrom: null,
  activeProviderThreadId: null,
  latestRunId: "r",
  activeRunId: null,
  pendingRuntimeRequest: null,
  latestVisibleMessage: null,
  hasActionableProposedPlan: false,
  itemCount: 1,
  visibleItemCount: 1,
  settledOverride: null,
  settledAt: null,
  archivedAt: null,
  deletedAt: null,
};

/** Projects and threads made up from `seed`, and what the user did to the folders. */
const world = (seed) => {
  let state = (seed * 2654435761) % 4294967296;
  const random = (below) => {
    state = (state * 1664525 + 1013904223) % 4294967296;
    return Math.floor((state / 4294967296) * below);
  };
  const chance = (percent) => random(100) < percent;
  const one = (...values) => values[random(values.length)];
  const projects = {};
  const threads = {};
  for (const server of ["env-a", "env-b"]) {
    projects[server] = Array.from({ length: random(6) + (server === "env-a" ? 1 : 0) }, (_, index) => {
      const place = one("lantern", "lantern", "kettle", "notes", "attic", "shed", "barn", "notes/");
      const root = `/${chance(20) ? "home" : server}/${place}`;
      const name = place.replace("/", "");
      const project = {
        id: `p${index}`,
        title: one(...TITLES),
        workspaceRoot: root,
        repositoryIdentity: ["lantern", "kettle", "barn"].includes(name)
          ? {
              canonicalKey: `github.com/acme/${name}`,
              locator: { source: "git-remote", remoteName: "origin", remoteUrl: `git@github.com:acme/${name}.git` },
              displayName: `acme/${name}`,
              owner: "acme",
              name,
              rootPath: root,
            }
          : null,
        createdAt: at(random(20)),
        updatedAt: at(20 + random(20)),
      };
      if (name === "shed") project.isScratch = true;
      if (chance(20)) project.pinnedAt = at(1);
      if (chance(20)) project.archivedAt = at(2);
      return project;
    });
    threads[server] = Array.from({ length: random(30) }, (_, index) => {
      const run = at(random(50));
      const running = chance(15);
      const waits = chance(5);
      const status = running || waits ? "running" : one("completed", "completed", "completed", "failed");
      const thread = {
        id: `t${index}`,
        projectId: chance(3) ? "gone" : `p${random(random(2) ? 6 : 2)}`,
        title: `t${index}`,
        status,
        lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: `t${index}` },
        latestRunRequestedAt: run,
        latestRunStartedAt: run,
        latestRunCompletedAt: status === "running" ? null : run,
        latestUserMessageAt: run,
        createdAt: at(random(10)),
        updatedAt: run,
      };
      if (status === "running") thread.activeRunId = "r";
      if (waits) thread.pendingRuntimeRequest = { id: "q", kind: one("command", "user_input"), createdAt: run };
      if (status === "failed") thread.lastErrorClass = one("usage_limit", "provider_error", null);
      if (chance(60)) thread.lastVisitedAt = chance(85) ? at(59) : at(0);
      if (chance(60)) thread.latestUserAuthoredMessageAt = chance(10) ? null : at(random(50));
      if (chance(6)) Object.assign(thread, { settledOverride: "settled", settledAt: at(55) });
      if (chance(6)) Object.assign(thread, { pinnedAt: at(55) });
      return thread;
    });
  }
  const count = Object.values(projects).flat().length;
  return {
    seed,
    projects,
    threads,
    preferred: one("env-a", "env-b"),
    order: one("updated_at", "created_at", "manual", "manual"),
    // Which folders are turned, whose "Show more" is pressed, and what is dragged where; each by
    // its place in the order of the folders, those out of it do nothing.
    turned: Array.from({ length: random(4) }, () => random(count)),
    all: Array.from({ length: random(3) }, () => random(count)),
    moves: Array.from({ length: random(4) }, () => [random(count), random(count)]),
    // The order an earlier session left, with a server that is away in it.
    left: chance(50) ? ["env-away:/x", ...(chance(50) ? ["env-b:/env-b/kettle", "env-away:/y", "env-a:/env-a/lantern"] : [])] : [],
    selected: chance(60) ? `env-a:t${random(20)}` : null,
  };
};

await withPackages(async (dir) => {
  const program = join(dir, "packages/client-runtime/program.ts");
  const store = "apps/web/src/uiStateStore.ts";
  const logic = "apps/web/src/components/Sidebar.logic.ts";
  const ranks = "apps/web/src/hooks/useSidebarProjectGroups.ts";
  writeFileSync(
    program,
    `
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { presentThreadShell } from "./src/state/models.ts";
import { filterVisibleThreadListThreads, partitionThreadList } from "./src/state/threadList.ts";
import { buildProjectFolderSections } from "./src/state/threadListLayout.ts";
import { sortWorkingThreadsBySend } from "./src/state/threadInbox.ts";
import { getThreadSortTimestamp, toSortableTimestamp } from "./src/state/threadSort.ts";
import { normalizeProjectPathForComparison } from "@t3tools/shared/path";
import { buildProjectGroups, getProjectOrderKey, pickableProjectGroups } from "./src/state/projectGrouping.ts";

type UiState = any; type ProjectSortRankEntry = any; type ProjectSortRanks = any;
type EnvironmentId = any; type ProjectId = any; type ScopedProjectRef = any;
const LEGACY_PROJECT_EXPANSION_DEFAULT_KEY = "legacy-project-expansion-default";
${slice(store, "const LEGACY_PROJECT_CWD_PREFERENCE_PREFIX", "\n")}
${slice(store, "export function legacyProjectCwdPreferenceKey", "\n}\n")}
}
${slice(store, "export function resolveProjectExpanded", "interface UiStateStore")}
${slice(logic, "export function orderItemsByPreferredIds", "export function resolveAdjacentThreadId")}
${slice(logic, "export function sidebarFolderExpansionKeys", "\n}\n")}
}
${slice(ranks, "export function sortLogicalProjectsByRanks", "export function useSidebarProjectGroups")}
const ranksOf = (projects: any, threads: any, sortOrder: any) => {
${slice(ranks, "      const fallbackTimestampByKey", "      const rawThreads")}
${slice(ranks, "      const maxThreadTimestampByKey", "    }).pipe(")}
};

const decode = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadShell));
const threadKey = (one: any) => one.environmentId + ":" + one.id;

export const answer = (base: any, world: any, now: string) => {
  const threads = Object.entries(world.threads).flatMap(([server, wire]: any) =>
    wire.map((one: any) => presentThreadShell(server, decode({ ...base, ...one })))) as any[];
  const projects = Object.entries(world.projects).flatMap(([environmentId, list]: any) =>
    list.map((one: any) => ({ ...one, environmentId }))) as any[];
  let state: any = { projectOrder: world.left, projectExpandedById: {} };
  const groupsNow = () => {
    const ordered = orderItemsByPreferredIds({
      items: projects,
      preferredIds: state.projectOrder,
      getId: getProjectOrderKey,
      getPreferenceIds: (project: any) => [getProjectOrderKey(project), legacyProjectCwdPreferenceKey(project.workspaceRoot)],
    });
    const groups = buildProjectGroups({
      projects: world.order === "manual" ? ordered : projects,
      groupScratchProjects: true,
      settings: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} },
      preferredEnvironmentId: world.preferred,
      // The one message it has names the group of the projects without a folder of their own.
    } as any, (() => "No project") as any).map((group: any) => ({
      ...group.representative,
      projectKey: group.key,
      displayName: group.label,
      memberProjects: group.members.map(({ physicalProjectKey, project }: any) => ({ ...project, physicalProjectKey })),
      memberProjectRefs: group.memberProjectRefs,
      pinned: group.pinned,
      archived: group.archived,
    }));
    return sortLogicalProjectsByRanks(
      groups as any,
      world.order === "manual" ? [] : ranksOf(projects, filterVisibleThreadListThreads(threads), world.order),
    ) as any[];
  };
  const foldersNow = () => {
    const groups = groupsNow();
    return [...pickableProjectGroups(groups), ...groups.filter((group: any) => group.archived)] as any[];
  };
  // A drop names two folders; the store takes their places among all groups.
  for (const [from, to] of world.moves) {
    const folders = foldersNow();
    if (!folders[from] || !folders[to]) continue;
    const groups = groupsNow();
    const place = (folder: any) => groups.findIndex((group) => group.projectKey === folder.projectKey);
    state = reorderProjects(state, groups, place(folders[from]), place(folders[to]));
  }
  const folders = foldersNow();
  for (const index of world.turned) {
    if (!folders[index]) continue;
    const keys = sidebarFolderExpansionKeys(folders[index]);
    state = setProjectExpanded(state, keys, !resolveProjectExpanded(state.projectExpandedById, keys));
  }
  const active = partitionThreadList({ threads, now, scopedProjectKeys: null, workingShelfEnabled: false } as any).activeThreads;
  const sections = buildProjectFolderSections({
    projectFolders: {
      groups: folders.map((group: any) => ({
        key: group.projectKey,
        memberProjectRefs: group.memberProjectRefs,
        keepEmpty: group.pinned && !group.archived,
      })),
      collapsedKeys: new Set(folders
        .filter((group: any) => !resolveProjectExpanded(state.projectExpandedById, sidebarFolderExpansionKeys(group)))
        .map((group: any) => group.projectKey)),
      showAllKeys: new Set(world.all.map((index: number) => folders[index]?.projectKey)),
    },
    activeThreads: sortWorkingThreadsBySend(active as any) as any,
    startIndex: 0,
    selectedThreadKey: world.selected,
  });
  return {
    order: state.projectOrder,
    groups: folders.map((group: any) => ({
      label: group.displayName,
      stands: group.environmentId + " " + group.id,
      pinned: group.pinned,
      archived: group.archived,
    })),
    folders: sections.folders.map((folder: any) => ({
      group: folders.findIndex((group: any) => group.projectKey === folder.key),
      open: !folder.collapsed,
      rows: sections.visibleThreads.slice(folder.startIndex, folder.startIndex + folder.rowCount).map(threadKey),
      hidden: folder.hiddenCount,
      dot: folder.dot,
      less: folder.canShowLess,
    })),
  };
};
`,
  );
  const { answer } = await import(program);
  const cases = Array.from({ length: WORLDS }, (_, seed) => {
    const made = JSON.parse(JSON.stringify(world(seed + 1)));
    return { ...made, expected: answer(THREAD, made, NOW) };
  });
  writeFileSync(
    new URL("expected/folders.json", import.meta.url),
    `{"now": ${JSON.stringify(NOW)}, "thread": ${JSON.stringify(THREAD)}, "cases": [\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]}\n`,
  );
  const all = cases.flatMap((one) => one.expected.folders);
  const dots = {};
  for (const { dot } of all) dots[dot] = (dots[dot] ?? 0) + 1;
  console.log(all.length, "folders", dots, all.filter((one) => one.less).length, "can show less", all.filter((one) => one.hidden > 0).length, "hide some");
});

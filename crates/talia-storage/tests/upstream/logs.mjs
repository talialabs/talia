// Which provider logs upstream's storage cleanup removes (`cleanFiles` and
// `deletedThreadProviderLogs` in storageCleanup.ts): real files, threads made up
// here. Started by record.sh as snapshots.mjs is. tests/it/logs.rs builds the
// same and compares.
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { DEFAULT_SERVER_SETTINGS } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import * as SqlClient from "effect/sql/SqlClient";

import * as HostProcess from "@t3tools/shared/HostProcess";

import * as ServerConfig from "./src/config.ts";
import * as GitManager from "./src/git/GitManager.ts";
import * as GitWorkflowService from "./src/git/GitWorkflowService.ts";
import * as Orchestrator from "./src/orchestration-v2/Orchestrator.ts";
import * as PendingSettleScripts from "./src/orchestration-v2/PendingSettleScripts.ts";
import * as ProjectionStore from "./src/orchestration-v2/ProjectionStore.ts";
import * as ProjectStore from "./src/orchestration-v2/ProjectStore.ts";
import * as ProviderSessionManager from "./src/orchestration-v2/ProviderSessionManager.ts";
import * as ThreadCommandExecutor from "./src/orchestration-v2/ThreadCommandExecutor.ts";
import * as ThreadManagement from "./src/orchestration-v2/ThreadManagementService.ts";
import * as Sqlite from "./src/persistence/Sqlite.ts";
import { providerThreadLogPath } from "./src/provider/EventNdjsonLogger.ts";
import { ServerActivation } from "./src/serverActivation.ts";
import * as Settings from "./src/serverSettings.ts";
import * as StorageCleanup from "./src/storageCleanup.ts";
import * as TerminalManager from "./src/terminal/Manager.ts";
import * as GitVcsDriver from "./src/vcs/GitVcsDriver.ts";
import * as TaskFolders from "./src/workspace/TaskFolders.ts";

const out = process.argv[2];
const DAY = 86_400_000;
const AFTER_DAYS = 3;

// Delegated thread ids are longer than a file name's part, which is then cut and
// hashed.
const long = `thread:delegated-task:command%3Amcp%3A91e55c9b-db60-48b7-9c5a-adbfa80e3351%3Adelegate-task%3A${"x".repeat(60)}`;
const THREADS = [
  { id: "thread:live" },
  { id: "thread:gone", deleted: true },
  { id: "thread:gone-young", deleted: true },
  { id: "thread:parent", deleted: true },
  { id: "thread:child", deleted: true, parent: "thread:parent" },
  // Two ids that name one file, one of them live.
  { id: "thread:sh ared", deleted: true },
  { id: "thread:sh?ared" },
  // Two that name one file, both deleted.
  { id: "thread:two wice", deleted: true },
  { id: "thread:two?wice", deleted: true },
  { id: `${long}-gone`, deleted: true },
  { id: `${long}-live` },
  { id: "thread:linked", deleted: true },
];

const run = () => {
  const top = realpathSync(mkdtempSync(join(tmpdir(), "logs-")));
  const [root, base] = ["root", "base"].map((name) => join(top, name));
  for (const folder of [root, base]) mkdirSync(folder);
  const settings = {
    ...DEFAULT_SERVER_SETTINGS,
    storageCleanup: { ...DEFAULT_SERVER_SETTINGS.storageCleanup, logsAfterDays: AFTER_DAYS },
  };
  const now = Date.now();
  const at = (days) => new Date(now - days * DAY).toISOString();
  const project = { id: "repo", title: "repo", workspaceRoot: root, trackedFolders: [] };
  const projectStore = {
    list: () => Effect.succeed([project]),
    listShells: () => Effect.succeed([project]),
  };
  const settingsService = {
    getSettings: Effect.succeed(settings),
    subscribeChanges: Effect.succeed(Stream.empty),
  };
  const give = (service, own) => Effect.provideService(service, own);

  const program = Effect.gen(function* () {
    const config = yield* ServerConfig.ServerConfig;
    const sql = yield* SqlClient.SqlClient;
    for (const thread of THREADS) {
      const payload = {
        id: thread.id, lineage: { rootThreadId: thread.parent ?? thread.id, parentThreadId: thread.parent ?? null },
      };
      const columns = yield* sql.unsafe("PRAGMA table_info(orchestration_v2_projection_threads)");
      const values = {
        thread_id: thread.id, project_id: "repo", title: "t", created_at: at(9), updated_at: at(9),
        deleted_at: thread.deleted ? at(1) : null, payload_json: JSON.stringify(payload),
      };
      for (const column of columns) {
        if (column.notnull && column.dflt_value === null && !(column.name in values)) {
          values[column.name] = column.type === "INTEGER" ? 0 : "";
        }
      }
      const given = Object.keys(values);
      yield* sql.unsafe(
        `INSERT INTO orchestration_v2_projection_threads (${given.join(", ")}) VALUES (${given.map(() => "?").join(", ")})`,
        given.map((name) => values[name]),
      );
    }

    // A file below the logs folder. `of` names the thread whose log it is.
    const files = [];
    const path = (thread) =>
      providerThreadLogPath(config.providerEventLogPath, thread).slice(config.logsDir.length + 1);
    const add = (name, further = {}) => files.push({ name, days: 9, ...further });
    for (const { id } of THREADS) {
      if (id === "thread:linked" || files.some((file) => file.name === path(id))) continue;
      add(path(id), id === "thread:gone-young" ? { days: 1 } : {});
    }
    add(`${path("thread:gone")}.1`);
    add(`${path("thread:live")}.1`);
    add(path("thread:no-row"));
    add("provider/events._global.log");
    add("server.log");
    add(path("thread:gone").slice("provider/".length));
    add(`provider/inner/${path("thread:gone").slice("provider/".length)}`);
    add("provider/events.thread-gone.ndjson");
    add(path("thread:linked"), { link: true });

    const outside = join(top, "outside.log");
    writeFileSync(outside, "mine");
    const old = (days) => new Date(now - days * DAY);
    utimesSync(outside, old(9), old(9));
    for (const file of files) {
      const target = join(config.logsDir, file.name);
      mkdirSync(dirname(target), { recursive: true });
      if (file.link) {
        symlinkSync(outside, target);
        continue;
      }
      writeFileSync(target, "x\n");
      utimesSync(target, old(file.days), old(file.days));
    }

    const threadCommands = yield* ThreadCommandExecutor.make;
    const context = yield* Layer.build(StorageCleanup.layer).pipe(
      give(Settings.ServerSettingsService, settingsService),
      give(ProjectStore.ProjectStoreV2, projectStore),
      give(ProjectionStore.ProjectionStoreV2, {
        getShellSnapshot: () => Effect.succeed({ threads: [], archivedThreads: [] }),
        getThreadWorktreePaths: () => Effect.succeed([]),
        getThreadShell: () => Effect.succeed(null),
        findThread: () => Effect.succeed(null),
      }),
      give(ThreadManagement.ThreadManagementService, {
        getShellSnapshot: () => Effect.succeed({ threads: [], archivedThreads: [] }),
      }),
      give(GitWorkflowService.GitWorkflowService, {}),
      give(ProviderSessionManager.ProviderSessionManagerV2, { isLive: () => Effect.succeed(false) }),
      give(Orchestrator.OrchestratorV2, { streamReactorEvents: () => Stream.empty }),
      give(GitManager.GitManager, { invalidateStatus: () => Effect.void }),
      give(TerminalManager.TerminalManager, { listMetadata: Effect.succeed([]) }),
      give(PendingSettleScripts.PendingSettleScripts, { has: () => false }),
      give(ThreadCommandExecutor.ThreadCommandExecutor, threadCommands),
      // Never active, so that it sweeps only when asked.
      give(ServerActivation, Effect.never),
      give(TaskFolders.TaskFolders, { list: () => Effect.succeed([]) }),
    );
    const service = Context.get(context, StorageCleanup.StorageCleanup);
    const report = yield* service.runNow;
    const entry = report.entries.find((it) => it.kind === "logs");
    const left = files.filter((file) => existsSync(join(config.logsDir, file.name))).map((file) => file.name);
    if (!existsSync(outside)) throw new Error("the file outside is gone");
    const threads = THREADS.map((thread) => ({ ...thread, file: path(thread.id) }));
    return {
      afterDays: AFTER_DAYS, threads, files, left,
      entry: { outcome: entry.outcome, reason: entry.reason, files: entry.files },
    };
  }).pipe(
    Effect.scoped,
    give(HostProcess.HomeDirectory, top),
    Effect.provide(
      Layer.mergeAll(GitVcsDriver.layer, Sqlite.layerMemory).pipe(
        Layer.provideMerge(ServerConfig.layerTest(root, base)),
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      ),
    ),
  );
  return Effect.runPromise(program).finally(() => rmSync(top, { recursive: true, force: true }));
};

writeFileSync(out, `${JSON.stringify(await run(), null, 1)}\n`);

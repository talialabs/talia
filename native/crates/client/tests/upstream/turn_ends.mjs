// Writes expected/turn_ends.json: what the line of a finished turn says, how long the turn took and
// what stays in sight beside it when the user, the server or something else ended it, as the
// `refurnish` fork of the web app shows made-up threads (`deriveMessagesTimelineRows`).
// `node turn_ends.mjs`; what it needs is said in refurnish.mjs.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withTimeline } from "./refurnish_timeline.mjs";

const at = (seconds) => new Date(Date.UTC(2026, 11, 21, 9, 0, 0) + seconds * 1000).toISOString();

// --- the made-up threads -------------------------------------------------------------------------

// An item of the run `r1` or `r2`, from one second to another.
const item = (run, type, from, to, rest = {}) => ({ run, type, from, to, ...rest });
const user = (run, from, inputIntent = "turn_start") =>
  item(run, "user_message", from, from, {
    text: "Please look at the garden plan.",
    inputIntent,
    createdBy: "user",
    creationSource: "web",
    attachments: [],
  });
const said = (run, from, text = "The north bed is done.") =>
  item(run, "assistant_message", from, from + 1, { text, streaming: false });
const command = (run, from, to = from + 2, rest = {}) =>
  item(run, "command_execution", from, to, { input: "ls beds", output: "north south", exitCode: 0, ...rest });
const cut = (run, from, to) => command(run, from, to, { status: "cancelled", exitCode: undefined });
// What `ProviderRuntimeRecoveryService` writes.
const shutDown = (run, from) =>
  item(run, "system_notice", from, from, {
    title: "Server shut down",
    message: "Cancelled because the server shut down before the provider work completed.",
  });
const restarted = (run, from) =>
  item(run, "system_notice", from, from, {
    title: "Server restarted",
    message: "Cancelled because the server restarted before the provider work completed.",
  });
const notice = (run, from) => item(run, "system_notice", from, from, { title: null, message: "The garden plan is long." });
// What `RestartContinuation` begins the next turn with.
const resumed = (run, from) =>
  item(run, "notification", from, from, {
    source: { kind: "system" },
    outcome: "updated",
    summary: "The server restarted and resumed this turn",
    detail: null,
  });
const asked = (run, from) => item(run, "run_interrupt_request", from, from, { message: null });
const stopped = (run, from, message = "Stopped by user") => item(run, "run_interrupt_result", from, from, { message });

const next = (from) => [user("r2", from), command("r2", from + 1), said("r2", from + 5, "Both beds are done.")];
const goesOn = (from) => [resumed("r2", from), command("r2", from + 1), said("r2", from + 5, "Both beds are done.")];

// Each with how its first run ended.
const CASES = {
  "a server that shut down, and went on": ["cancelled", [user("r1", 0), command("r1", 2), cut("r1", 6, 70), shutDown("r1", 70), ...goesOn(300)]],
  "a server that was gone for long": ["cancelled", [user("r1", 0), command("r1", 2), said("r1", 6), restarted("r1", 4000), ...goesOn(4001)]],
  "a server that shut down, then a message": ["cancelled", [user("r1", 0), command("r1", 2), cut("r1", 6, 70), shutDown("r1", 70), ...next(300)]],
  "a server that shut down after a reply": ["cancelled", [user("r1", 0), command("r1", 2), said("r1", 6), shutDown("r1", 40), ...next(300)]],
  "a server that shut down after a message sent in": ["cancelled", [user("r1", 0), command("r1", 2), user("r1", 5, "steer"), cut("r1", 6, 70), shutDown("r1", 70), ...next(300)]],
  "a server that shut down, and nothing since": ["cancelled", [user("r1", 0), command("r1", 2), said("r1", 6), shutDown("r1", 40)]],
  "the user stopped it": ["interrupted", [user("r1", 0), command("r1", 2), cut("r1", 6, 30), asked("r1", 29), stopped("r1", 30), ...next(300)]],
  "the user stopped it, and nothing since": ["interrupted", [user("r1", 0), command("r1", 2), cut("r1", 6, 30), asked("r1", 29), stopped("r1", 30)]],
  "something else stopped it": ["interrupted", [user("r1", 0), command("r1", 2), stopped("r1", 30, "The provider went away"), ...next(300)]],
  "a stop was asked for, and it ended first": ["completed", [user("r1", 0), command("r1", 2), asked("r1", 5), said("r1", 6), ...next(300)]],
  "nothing tells what stopped it": ["interrupted", [user("r1", 0), command("r1", 2), ...next(300)]],
  "a word of the server in the middle": ["completed", [user("r1", 0), command("r1", 2), notice("r1", 5), command("r1", 6), said("r1", 9), ...next(300)]],
  "a word of the server after the answer": ["completed", [user("r1", 0), command("r1", 2), said("r1", 6), notice("r1", 90), ...next(300)]],
  "only a word of the server": ["completed", [user("r1", 0), notice("r1", 90), ...next(300)]],
};

const thread = (parts) =>
  parts.map(({ run, type, from, to, ...rest }, index) => {
    const id = `${{ user_message: "u", assistant_message: "a", system_notice: "n", notification: "w" }[type] ?? "c"}${index}`;
    return {
      id,
      threadId: "t",
      runId: run,
      nodeId: null,
      ordinal: index,
      status: "completed",
      title: null,
      startedAt: at(from),
      completedAt: at(to),
      updatedAt: at(to),
      ...(type.endsWith("_message") ? { messageId: id } : {}),
      type,
      ...rest,
    };
  });

// --- the fork's rows -----------------------------------------------------------------------------

await withTimeline(({ deriveTimelineEntriesFromVisibleTurnItems, deriveMessagesTimelineRows, DateTime }) => {
  const time = (value) => DateTime.makeUnsafe(value);
  const cases = Object.entries(CASES).map(([name, [status, parts]]) => {
    const items = thread(parts);
    const runs = ["r1", "r2"].flatMap((id, index) => {
      const own = parts.filter((part) => part.run === id);
      if (own.length === 0) return [];
      const [from, to] = [Math.min(...own.map((part) => part.from)), Math.max(...own.map((part) => part.to))];
      return [
        {
          id,
          ordinal: index + 1,
          status: id === "r1" ? status : "completed",
          userMessageId: null,
          requestedAt: at(from),
          startedAt: at(from),
          completedAt: at(to),
        },
      ];
    });
    const latest = runs.at(-1);
    const timelineEntries = deriveTimelineEntriesFromVisibleTurnItems({
      visibleTurnItems: items.map((one, position) => ({
        visibility: "local",
        sourceThreadId: "t",
        sourceItemId: one.id,
        position,
        item: { ...one, startedAt: time(one.startedAt), completedAt: time(one.completedAt), updatedAt: time(one.updatedAt) },
      })),
      optimisticMessages: [],
      attempts: [],
    });
    const rows = (expanded) =>
      deriveMessagesTimelineRows({
        timelineEntries,
        latestRun: { runId: latest.id, status: latest.status, startedAt: latest.startedAt, completedAt: latest.completedAt },
        isWorking: false,
        turnDiffSummaries: [],
        supportsConversationRollback: false,
        toolCallVisibility: "showAll",
        expandedRunIds: new Set(expanded ? ["r1", "r2"] : []),
        expandedWorkGroupIds: new Set(items.map((one) => `work-group:${one.id}`)),
      }).flatMap((row) => {
        switch (row.kind) {
          case "turn-fold":
            return [row.label];
          case "message":
            return [row.message.id];
          case "work":
            return row.groupedEntries.map((one) => one.id);
          case "event":
            return [row.projectedItem.item.id];
          default:
            return [];
        }
      });
    return { name, runs, attempts: [], items, rows: rows(false), pressed: rows(true) };
  });
  writeFileSync(join(import.meta.dirname, "expected/turn_ends.json"), `${JSON.stringify(cases, null, 1)}\n`);
});

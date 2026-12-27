// parity/run: plays scenarios against upstream and against a target, compares
// what each did, and writes the statuses into list.tsv. See README.md.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

import { UPSTREAM } from "./lib/upstream.mjs";
import { LIST, PARITY, readList, rowId, writeList } from "./lib/table.mjs";

const { readIgnored } = await import("./lib/run/compare.mjs");
const { createRoot, createSandbox, removeRoot, withScopes } = await import("./lib/run/sandbox.mjs");
const { killEverything } = await import("./lib/run/server.mjs");
const { inTaliasNames, withoutAdded, withoutFeedback, withoutRaces, withoutRacingRefs, withoutRacingRequests } = await import("./lib/run/racing.mjs");
const { uncounted } = await import("./lib/run/uncounted.mjs");
const { withoutNodeEnds } = await import("./lib/run/nodeends.mjs");
const { withoutSecondEnds } = await import("./lib/run/twice.mjs");
const { derived } = await import("./lib/run/derived.mjs");
const { runSide } = await import("./lib/run/side.mjs");
const { collect, httpRouter, judge } = await import("./lib/run/verdict.mjs");

const UPSTREAM_COMMAND = "node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";

const usage = `usage: parity/run <scenario>... | --priority N | --all
  --against <command>  the server under test; default "upstream". Placeholders:
                       {port} {base_dir} {project} {upstream}
  --talia <binary>     the same, for a binary that takes upstream's arguments
  --write, --no-write  whether to write statuses into list.tsv; the default is
                       to write, except against "upstream"
  --serial             start the two servers one after the other
  --jobs N             play N scenarios at once; their lines come as they end
  --shard i/n          only each n-th of the chosen scenarios, from the i-th, for machines side by side
  --known              a failing step that is listed in known.tsv does not fail its scenario
  --verbose            every step, not only the first that failed
  --keep               keep the sandboxes (their paths are printed)
  --dump <directory>   write both sides' records there, as JSON
  --list               name the scenarios and stop`;

let options;
try {
  options = parseArgs({
    allowPositionals: true,
    options: {
      against: { type: "string", default: "upstream" },
      talia: { type: "string" },
      priority: { type: "string" },
      all: { type: "boolean" },
      write: { type: "boolean" },
      "no-write": { type: "boolean" },
      serial: { type: "boolean" },
      jobs: { type: "string", default: "1" },
      shard: { type: "string", default: "1/1" },
      known: { type: "boolean" },
      verbose: { type: "boolean" },
      keep: { type: "boolean" },
      dump: { type: "string" },
      list: { type: "boolean" },
      help: { type: "boolean" },
    },
  });
} catch (error) {
  console.error(`${error.message}\n${usage}`);
  process.exit(2);
}
const { values, positionals } = options;

const scenarios = [];
for (const file of readdirSync(join(PARITY, "scenarios")).sort()) {
  if (!file.endsWith(".mjs")) continue;
  const { default: scenario } = await import(join(PARITY, "scenarios", file));
  scenarios.push({ covers: [], ...scenario, name: file.slice(0, -".mjs".length) });
}

if (values.help) {
  console.log(usage);
  process.exit(0);
}
if (values.list) {
  for (const scenario of scenarios) console.log(`${scenario.priority}\t${scenario.name}\t${scenario.title}`);
  process.exit(0);
}

const unknown = positionals.filter((name) => !scenarios.some((scenario) => scenario.name === name));
const [part, parts] = values.shard.split("/").map(Number);
if (!(part >= 1 && part <= parts)) {
  console.error("--shard is like 1/3");
  process.exit(2);
}
const selected = scenarios
  .filter(
    (scenario) =>
      values.all || positionals.includes(scenario.name) || String(scenario.priority) === values.priority,
  )
  .filter((_, index) => index % parts === part - 1);
if (unknown.length > 0 || selected.length === 0) {
  console.error(unknown.length > 0 ? `no such scenario: ${unknown.join(", ")}` : "no scenario selected");
  console.error(usage);
  process.exit(2);
}

// The server runs in the scenario's project, so the binary's path is made absolute.
const talia =
  values.talia && `'${resolve(values.talia)}' serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}`;
if (values.talia && !existsSync(values.talia)) {
  console.error(`no such binary: ${values.talia}`);
  process.exit(2);
}
const command = talia || (values.against === "upstream" ? UPSTREAM_COMMAND : values.against);
// A step that is let through says nothing about its rows, so such a run writes none.
const write = !values.known && (values.write ?? (values["no-write"] ? false : command !== UPSTREAM_COMMAND));
const ignored = readIgnored();
/** Keys talia adds wherever the server describes itself. */
const ADDED = {
  agentSessionImportProgress: "the redesign's import dialog asks for it",
  agentSessionList: "talia's own: its app asks for it",
  appImport: "talia's own: its app offers the import from the other app with it",
};
// The steps known to fail, and what this run found of each.
const notYet = !values.known
  ? []
  : readFileSync(join(PARITY, "known.tsv"), "utf8")
      .split("\n")
      .filter((line) => line !== "" && !line.startsWith("#"))
      .map((line) => {
        const [scenario, step, reason] = line.split("\t");
        if (!scenario || !step || !reason?.trim()) throw new Error(`known.tsv: needs scenario, step and reason: ${line}`);
        return { scenario, step, reason };
      });
const list = readList();
const route = httpRouter(list.rows);

const roots = new Set();
const abort = (code) => {
  killEverything();
  if (!values.keep) for (const root of roots) removeRoot(root);
  process.exit(code);
};
for (const [signal, code] of [["SIGINT", 130], ["SIGTERM", 143], ["SIGHUP", 129]]) process.on(signal, () => abort(code));
process.on("uncaughtException", (error) => {
  console.error(error);
  abort(2);
});
process.on("exit", killEverything);

async function play(scenario) {
  const root = createRoot();
  roots.add(root);
  try {
    const sides = [
      { scenario, sandbox: createSandbox(root, "a", scenario), command: UPSTREAM_COMMAND, upstream: UPSTREAM },
      { scenario, sandbox: createSandbox(root, "b", scenario), command, upstream: UPSTREAM },
    ];
    // Upstream's side never: see there.
    if (talia) withScopes(sides[1].sandbox.env);
    const [reference, target] = values.serial
      ? [await runSide(sides[0]), await runSide(sides[1])]
      : await Promise.all(sides.map(runSide));
    if (values.dump) {
      mkdirSync(values.dump, { recursive: true });
      for (const [name, side] of [["upstream", reference], ["target", target]]) {
        writeFileSync(join(values.dump, `${scenario.name}.${name}.json`), JSON.stringify(side.records, null, 2));
      }
    }
    // A scenario that does not work against upstream says nothing about the target.
    if (reference.error) return { error: `against upstream itself: ${reference.error.message}`, steps: [] };
    const compared = (side) => {
      const once = scenario.endedTwice ? withoutSecondEnds(side, scenario.endedTwice) : side;
      const ended = withoutNodeEnds(once, scenario.racingNodeEnds);
      const asked = withoutRacingRequests(inTaliasNames(withoutFeedback(ended)), scenario.racingRequests);
      const raced = withoutRacingRefs(withoutRaces(asked, scenario.racing), scenario.racingRefs);
      // The capabilities a scenario names are of what talia has not built yet.
      const settled = scenario.unbuilt ? withoutAdded(raced, scenario.unbuilt) : raced;
      const counted = scenario.uncounted ? uncounted(settled) : settled;
      return scenario.derived ? derived(counted) : counted;
    };
    const steps = judge(compared(reference), withoutAdded(compared(target), { ...ADDED, ...scenario.adds }), ignored);
    return { steps, error: target.error?.message };
  } finally {
    if (values.keep) console.error(`${scenario.name}: kept ${root}`);
    else {
      removeRoot(root);
      roots.delete(root);
    }
  }
}

const statuses = new Map();
const results = [];
const began = Date.now();
const width = Math.max(...selected.map((scenario) => scenario.name.length), 8);
console.log(`${"scenario".padEnd(width)}  result   steps   time   first difference`);

async function report(scenario) {
  const started = Date.now();
  let outcome;
  try {
    outcome = await play(scenario);
  } catch (error) {
    outcome = { error: error.message, steps: [] };
  }
  const listed = notYet.filter((one) => one.scenario === scenario.name);
  if (!outcome.error) {
    for (const one of listed) one.found = outcome.steps.find((step) => step.label === one.step)?.status ?? "absent";
  }
  for (const step of outcome.steps) {
    if (step.status !== "pass" && listed.some((one) => one.step === step.label)) step.status = "known";
  }
  const bad = outcome.steps.filter((step) => step.status !== "pass" && step.status !== "known");
  const expected = outcome.steps.filter((step) => step.status === "known").length;
  const passed = bad.length === 0 && !outcome.error;
  const found = bad.find((step) => step.status !== "unreached") ?? bad[0];
  const result = passed ? "pass" : found?.status === "missing" ? "MISSING" : "FAIL";
  const first = outcome.error
    ? outcome.error.split("\n")[0]
    : found
      ? `${found.label} ${found.detail}`
      : expected > 0
        ? `(${expected} known to fail)`
        : "";
  results.push(result);
  console.log(
    [
      scenario.name.padEnd(width),
      result.padEnd(7),
      `${outcome.steps.length - bad.length - expected}/${outcome.steps.length}`.padEnd(6),
      `${((Date.now() - started) / 1000).toFixed(1)}s`.padStart(5),
      first,
    ].join("  "),
  );
  if (values.verbose) {
    if (outcome.error) console.log(outcome.error.replaceAll(/^/gm, "    "));
    for (const step of outcome.steps) {
      console.log(`    ${step.status.padEnd(9)} ${step.label}${step.detail ? `: ${step.detail}` : ""}`);
    }
  }
  collect(statuses, { steps: outcome.steps, covers: scenario.covers, passed, route });
}

const waiting = [...selected];
const jobs = Math.max(1, Number(values.jobs) || 1);
await Promise.all(
  Array.from({ length: jobs }, async () => {
    while (waiting.length > 0) await report(waiting.shift());
  }),
);

const failed = results.filter((result) => result !== "pass").length;
console.log(
  `\n${results.length - failed} of ${results.length} scenarios pass, ${((Date.now() - began) / 1000).toFixed(1)}s`,
);
for (const { scenario, step, reason, found } of notYet) {
  if (found === "pass") console.log(`take out of known.tsv: ${scenario}, "${step}" passes`);
  else if (found === "absent") console.log(`take out of known.tsv: ${scenario}, "${step}" is no step`);
  else if (found) console.log(`known to fail: ${scenario}, "${step}" (${reason})`);
}

const known = new Set(list.rows.map(rowId));
const unlisted = [...statuses.keys()].filter((row) => !known.has(row)).sort();
if (unlisted.length > 0) console.log(`exercised but not in the list: ${unlisted.join(", ")}`);

const counts = {};
for (const row of list.rows) {
  const status = statuses.get(rowId(row));
  // A run of everything leaves no status of an earlier target behind.
  const next = status ?? (values.all ? "untested" : row.status);
  const priority = (counts[row.priority] ??= { pass: 0, fail: 0, missing: 0, untested: 0 });
  priority[status ?? "untested"] += 1;
  row.status = next;
}
console.log("\nrows of the list this run exercised");
console.log("priority  pass  fail  missing  not exercised");
for (const [priority, count] of Object.entries(counts).sort()) {
  console.log(
    [priority.padEnd(8), count.pass, count.fail, count.missing, count.untested]
      .map((value, index) => (index === 0 ? value : String(value).padStart([0, 4, 4, 7, 13][index])))
      .join("  "),
  );
}
// What the selected priority names but no scenario touched: the gaps to fill.
if (values.verbose && (values.priority || values.all)) {
  const wanted = values.all ? "1" : values.priority;
  const gaps = list.rows.filter((row) => row.priority === wanted && !statuses.has(rowId(row)));
  if (gaps.length > 0) console.log(`\npriority ${wanted} rows no step exercised:\n${gaps.map(rowId).join(", ")}`);
}
if (write) {
  writeList(list);
  console.log(`\nstatuses written to ${LIST}`);
}
process.exit(failed === 0 ? 0 : 1);

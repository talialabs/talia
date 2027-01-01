// Checks what is easy to get wrong without noticing: node check.mjs [<a built watch>]
//   the rule for "the page has moved", in the recorder itself, on kept pictures of both apps (movements.json.gz)
//   and the table, when the wheel failed in more rounds of one app than of the other, or a file is from before that wheel.
// movements.json.gz has, for each tape, its pictures as the recorder's rule sees them, the greys of each line together, and
// `moves`: which of them show the page elsewhere than the one before. That was found another way, by looking how far up or
// down one picture has to be shifted to be the other. The words in the pictures are invented (home.mjs).
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { gunzipSync } from "node:zlib";

import { better, report, summary } from "./report.mjs";

const APPS = ["T3 Code", "talia"];
const round = (app, n, more) => ({ app, on: 1, round: n, test: "scroll", seconds: 6, cpu_ms: app === "talia" ? 1000 : 2000, turns: 300, wheel_ms: 5000, turn_late_ms: 1, bare_ms: 0, page_first_ms: 40, page_moves: 280, page_gap_ms: 60, page_stops: 1, page_stood_ms: 60, ...more });
const late = { error: "the wheel did not keep time: a turn came 40 ms late", turn_late_ms: 40 };
const rounds = (spoiled) => APPS.flatMap((app, i) => [1, 2, 3, 4, 5, 6].map((n) => round(app, n, n <= spoiled[i] && late)));
const rows = (results) => new Map(summary(results, APPS).flatMap(({ rows }) => rows).filter(({ cells }) => cells.some(({ good, failed }) => good.length || failed)).map((row) => [row.label, row]));
const said = (results, label) => better(rows(results).get(label), APPS);
const machine = { apps: APPS.map((name) => ({ name, version: "0" })), rounds: 6, chip: "none" };
assert.equal(said(rounds([0, 0]), "Processor time while it scrolls"), "talia **2.0×**");
assert.equal(said(rounds([1, 1]), "Processor time while it scrolls"), "talia **2.0×**");
// One that lost a round still wins when even its worst is better than the other, and no longer when that decided it. One that
// was not better before is not made so by a round that nobody saw, and the other gains nothing by it either.
const cpu = "Processor time while it scrolls";
const each = (t3, talia, spoiled) => [t3, talia].flatMap((all, i) => all.map((cpu_ms, n) => round(APPS[i], n + 1, { cpu_ms, ...(n < spoiled[i] && late) })));
assert.equal(said(rounds([0, 1]), cpu), "talia **2.0×**");
assert.equal(said(rounds([2, 0]), cpu), "talia **2.0×**");
const close = [[1100, 1100, 1100, 1100, 1100, 1100], [1000, 1000, 1000, 1000, 1000, 1200]];
assert.equal(said(each(...close, [0, 0]), cpu), "talia **1.1×**");
assert.equal(said(each(...close, [0, 1]), cpu), "not told: the wheel failed unequally");
assert.equal(said(each(...close, [1, 1]), cpu), "talia **1.1×**");
assert.equal(said(each(close[1], close[0], [1, 0]), cpu), "not told: the wheel failed unequally");
// What the spoiled round itself had counts, when that is worse than the good ones.
assert.equal(said(each(close[0], [5000, 1000, 1000, 1000, 1000], [0, 1]), cpu), "talia **1.1×**");
assert.equal(said(each(close[0], [5000, 5000, 1000, 1000, 1000, 1000], [0, 2]), cpu), "not told: the wheel failed unequally");
assert.equal(said(each([1000, 1000, 1000, 1000, 1000], [1000, 1020, 1000, 1500, 1000], [0, 1]), cpu), "not told: the wheel failed unequally");
// 5 % on every machine, not on the middle one only.
const three = (talia) => [1, 2, 3].flatMap((on) => rounds([0, 0]).map((r) => ({ ...r, on, cpu_ms: r.app === "talia" ? talia[on - 1] : 1000 })));
assert.equal(said(three([900, 900, 940]), cpu), "talia **1.1×**");
assert.equal(said(three([900, 900, 990]), cpu), "no clear difference");
assert.equal(said(three([1100, 1100, 1010]), cpu), "no clear difference");
// A new thread: the stricter end. One that never came or only as the recording ended has failed, for both apps alike.
const opened = (ends) => APPS.flatMap((app, i) => ends[i].map((fine_ms, n) => ({ app, on: 1, round: n + 1, test: "new-thread", seconds: 4, still_ms: 20, fine_ms })));
assert.equal(said(opened([[100, 100, 100, 100], [50, 50, 50, 50]]), "New thread"), "talia **2.0×**");
for (const i of [0, 1]) {
  const ends = [[100, 100, 100, 100, 100, 100], [50, 50, 50, 50, 50, 50]];
  ends[i].splice(0, 2, null, 3900);
  const { cells } = rows(opened(ends)).get("New thread");
  assert.deepEqual(cells.map(({ good, failed }) => [good.length, failed]), i ? [[6, 0], [4, 2]] : [[4, 2], [6, 0]]);
}
// Fewer is not always better, and an app that lost a whole machine is not compared.
const moves = "Times the page moves, a second (more is better)";
assert.equal(said(rounds([0, 1]).map((r) => (r.app === "talia" && !r.error ? { ...r, page_moves: 140 } : r)), moves), "T3 Code **2.0×**");
assert.equal(said(rounds([0, 6]), cpu), "-");
assert.equal(said(rounds([0, 0]), "Latest turn of the wheel"), "not of the apps");
assert.match(report(machine, rounds([2, 0])), /came too late: 2 of T3 Code and 0 of talia\./);
assert.doesNotMatch(report(machine, rounds([0, 0])), /came too late/);
const before = rounds([0, 0]).map(({ turns, turn_late_ms, page_first_ms, page_moves, page_gap_ms, page_stops, page_stood_ms, ...old }) => ({ ...old, moves: 200, stutters: 3, gap_ms: 90, stood_ms: 200, first_ms: 50 }));
assert.equal(rows(before).size, 0);
console.log("the table: right");

const [watch] = process.argv.slice(2);
if (watch) {
  const tapes = JSON.parse(gunzipSync(readFileSync(join(import.meta.dirname, "movements.json.gz"))));
  const folder = mkdtempSync(join(tmpdir(), "bench-check-"));
  try {
    writeFileSync(join(folder, "tapes.json"), JSON.stringify(tapes));
    const found = JSON.parse(execFileSync(resolve(watch), ["rule", join(folder, "tapes.json")], { encoding: "utf8" }));
    tapes.forEach(({ from, pictures, moves }, i) => {
      assert.deepEqual(found[i], moves, from);
      console.log(`${from}: ${moves.length} movements in ${pictures.length} pictures, right`);
    });
  } finally { rmSync(folder, { recursive: true, force: true }); }
}

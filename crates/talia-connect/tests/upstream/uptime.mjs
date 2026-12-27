// Has upstream's own alwaysOn.ts write down when a machine is on, in several
// courses of days, and say whether it is one that stays on, to
// expected/uptime.json, which src/uptime.rs compares with. Started by record.sh;
// nothing is written inside the upstream checkout.

import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const file = NodePath.join(process.env.TALIA_UPSTREAM, "apps/server/src/cloud/alwaysOn.ts");
const { recordUptime, classifyAlwaysOn } = await import(pathToFileURL(file).href);

const SLOT = 5 * 60_000;
const HOUR = 12 * SLOT;
const DAY = 24 * HOUR;
const START = 1_767_323_045_678;
const AFTER = [-SLOT, -1, 0, SLOT, HOUR, 2 * HOUR, 12 * HOUR, DAY, 2 * DAY, 3 * DAY, 9 * DAY];

/** On for some time, with a check every five minutes, and then off. */
const part = (on, then = 0, every = SLOT) => ({ on: Math.ceil(on / every), every, then });
const times = (count, ...parts) => Array.from({ length: count }, () => parts).flat();

const courses = [
  { name: "the first check", parts: [part(SLOT)] },
  { name: "never off", parts: times(5, part(DAY)) },
  { name: "from the first moment of a slot", from: 0, parts: times(4, part(DAY)) },
  { name: "before 1970", from: -2 * DAY - 1, parts: times(4, part(DAY)) },
  { name: "22 hours a day", parts: times(4, part(22 * HOUR, 2 * HOUR)) },
  { name: "a check less than 22 hours", parts: times(4, part(22 * HOUR - SLOT, 2 * HOUR + SLOT)) },
  { name: "a laptop in the day", parts: times(5, part(10 * HOUR, 14 * HOUR)) },
  { name: "a day of work on it", parts: [part(4 * DAY), part(SLOT, DAY), part(3 * DAY)] },
  { name: "off for a week", parts: [part(3 * DAY, 7 * DAY), part(DAY), part(DAY), part(DAY)] },
  { name: "checks that come late", parts: times(4, part(DAY, 0, SLOT + 9_000)) },
  { name: "several checks in a slot", parts: times(3, part(DAY, 0, 70_000)) },
  { name: "a clock that was put back an hour", parts: [part(2 * DAY, -HOUR), part(HOUR / 2), part(DAY)] },
  { name: "a clock that was put back to 1970", parts: [part(2 * DAY, -START), part(DAY), part(2 * DAY)] },
  { name: "a clock that was a year ahead", parts: [part(DAY, 365 * DAY), part(HOUR, -366 * DAY), part(2 * DAY)] },
];

for (const course of courses) {
  course.from ??= START;
  let now = course.from;
  let history = null;
  // Each its own: days that are alike are one object in the list above.
  course.parts = course.parts.map((one) => ({ ...one }));
  for (const one of course.parts) {
    for (let check = 0; check < one.on; check++) {
      history = recordUptime(history, now);
      now += one.every;
    }
    now += one.then;
    const { since, slots } = history;
    one.kept = {
      since,
      count: slots.length,
      first: slots[0],
      last: slots.at(-1),
      sum: slots.reduce((sum, slot) => sum + slot, 0),
    };
    one.asked = AFTER.map((after) => ({
      after,
      alwaysOn: classifyAlwaysOn(history, now + after) ?? null,
    }));
  }
}
NodeFS.writeFileSync(
  NodePath.join(here, "expected/uptime.json"),
  `${JSON.stringify({ courses }, null, 1)}\n`,
);

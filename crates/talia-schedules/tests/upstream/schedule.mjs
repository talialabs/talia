// Writes what upstream's own `scheduledTasks/Schedule.ts` answers for generated
// schedules, zones and instants. Run by regenerate.sh, on stdin, in upstream's
// apps/server:
//
//   node --input-type=module - <out.json> < schedule.mjs
//
// The generator is seeded: the same upstream and the same time zone data give
// the same file.
import * as NodeFS from "node:fs";

import * as DateTime from "effect/DateTime";

import * as Schedule from "./src/scheduledTasks/Schedule.ts";

const [out] = process.argv.slice(2);

let seed = 0x2545_f491;
const random = () => {
  seed = (seed + 0x6d2b_79f5) | 0; // mulberry32
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const below = (n) => Math.floor(random() * n);
const pick = (list) => list[below(list.length)];
const between = (low, high) => low + below(high - low);

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

// Zones whose rules have been stable over these years, among them every kind of
// odd change: at midnight, by half an hour, at 45 minutes past, "negative"
// daylight saving, and one that moved its standard time (Nuuk).
const zones = [
  "UTC",
  "America/New_York",
  "America/St_Johns",
  "America/Havana",
  "America/Santiago",
  "America/Sao_Paulo",
  "America/Nuuk",
  "Europe/London",
  "Europe/Dublin",
  "Europe/Berlin",
  "Asia/Kathmandu",
  "Asia/Kolkata",
  "Australia/Lord_Howe",
  "Australia/Sydney",
  "Pacific/Auckland",
  "Pacific/Chatham",
];
const zonedAt = (ms, zone) =>
  DateTime.setZone(DateTime.makeUnsafe(ms), DateTime.zoneMakeNamedUnsafe(zones[zone]));
const offsetAt = (ms, zone) => DateTime.zonedOffset(zonedAt(ms, zone));

// Years that are over: Node's time zone data and the machine's may be different
// releases, and they disagree about what is still to come (Cuba from 2026).
const start = Date.UTC(2015, 0, 1);
const end = Date.UTC(2025, 0, 1);
const transitions = zones.map((_, zone) => {
  const found = [];
  let previous = offsetAt(start, zone);
  for (let day = start + DAY; day < end; day += DAY) {
    const offset = offsetAt(day, zone);
    if (offset === previous) continue;
    let low = day - DAY;
    let high = day;
    while (high - low > MINUTE) {
      const middle = low + Math.floor((high - low) / 2 / MINUTE) * MINUTE;
      if (offsetAt(middle, zone) === previous) low = middle;
      else high = middle;
    }
    found.push({ at: high, before: previous, after: offset });
    previous = offset;
  }
  return found;
});
const changing = zones.map((_, zone) => zone).filter((zone) => transitions[zone].length > 0);

const two = (n) => String(n).padStart(2, "0");
const timeOfDay = (hour, minute) => `${two(((hour % 24) + 24) % 24)}:${two(minute)}`;
const anyTime = () =>
  pick([
    () => timeOfDay(below(24), below(60)),
    () => pick(["00:00", "00:30", "01:00", "01:30", "02:00", "02:30", "03:00", "23:30", "23:59"]),
    () => `${below(10)}:${two(below(60))}`,
  ])();
// A time of day at or next to the hour the clock skips or repeats.
const timeNear = ({ at, before, after }) => {
  const wall = new Date(at + pick([before, after]));
  return timeOfDay(wall.getUTCHours() + pick([-1, 0, 0, 0, 1]), pick([0, 0, 1, 15, 30, 45, 59]));
};
const weekdays = () => {
  const roll = below(6);
  if (roll < 2) return undefined;
  if (roll === 2) return pick([[], [0, 1, 2, 3, 4, 5, 6], [6, 0, 6], [1, 2, 3, 4, 5]]);
  return Array.from({ length: 1 + below(3) }, () => below(7));
};
const fixed = (time) => {
  const days = weekdays();
  return { type: "fixed_time", timeOfDay: time, ...(days === undefined ? {} : { weekdays: days }) };
};
const instant = () => between(start, end) - (random() < 0.5 ? 0 : between(0, MINUTE));
const nearTransition = (transition) =>
  transition.at + pick([between(-8 * DAY, 2 * DAY), between(-26 * HOUR, 26 * HOUR)]);
const interval = () => ({
  type: "interval",
  everyMs: pick([
    () => 1 + below(120_000),
    () => pick([1, 59_999, 60_000, 60_001, 90_000, HOUR, DAY, 7 * DAY]),
    () => 1 + below(30 * DAY),
    () => pick([9_007_199_254_740_991, 8_640_000_000_000_000]),
  ])(),
});
const offsetText = (minutes) =>
  minutes === 0 && random() < 0.5
    ? "Z"
    : `${minutes < 0 ? "-" : "+"}${two(Math.floor(Math.abs(minutes) / 60))}:${two(Math.abs(minutes) % 60)}`;
const runAtText = (ms) => {
  const minutes = pick([0, 0, 60, -300, 345, -210, 765]);
  const wall = new Date(ms + minutes * MINUTE).toISOString().slice(0, 23);
  const cut = pick([wall, wall, wall.slice(0, 19), wall.slice(0, 16)]);
  return `${cut}${offsetText(minutes)}`;
};

// An instant beyond a `Date`'s range has no ISO form, so upstream's service
// ends up with no next run.
const millis = (value) => {
  if (value === null) return null;
  const at = DateTime.toEpochMillis(value);
  return Math.abs(at) <= 8_640_000_000_000_000 ? at : null;
};
const next = [];
const addNext = (schedule, zone, from, due = null) => {
  process.env.TZ = zones[zone];
  let answer;
  try {
    answer = millis(
      Schedule.nextScheduledRunAt(
        schedule,
        zonedAt(from, zone),
        due === null ? undefined : DateTime.makeUnsafe(due),
      ),
    );
  } catch {
    answer = null;
  }
  next.push([schedule, zone, from, due, answer]);
};

for (let i = 0; i < 2400; i += 1) {
  const zone = pick(changing);
  const transition = pick(transitions[zone]);
  addNext(fixed(timeNear(transition)), zone, nearTransition(transition));
}
// From exactly an occurrence, the next one is a later day.
for (let i = 0; i < 300; i += 1) {
  const zone = pick(changing);
  const transition = pick(transitions[zone]);
  const schedule = fixed(timeNear(transition));
  const first = Schedule.nextScheduledRunAt(schedule, zonedAt(nearTransition(transition), zone));
  addNext(schedule, zone, millis(first) + pick([0, 0, -1, 1]));
}
for (let i = 0; i < 600; i += 1) addNext(fixed(anyTime()), below(zones.length), instant());
for (let i = 0; i < 500; i += 1) {
  const from = instant();
  const schedule = interval();
  const span = Math.min(Math.max(schedule.everyMs, MINUTE), 40 * DAY);
  const due = pick([null, from - below(4 * span), from + below(span), from, from - span]);
  addNext(schedule, below(zones.length), from, due);
}
for (let i = 0; i < 300; i += 1) {
  const from = instant();
  const at = from + pick([between(-DAY, DAY), 0, 1, -1, between(-400 * DAY, 400 * DAY)]);
  const runAt = random() < 0.85 ? runAtText(at) : new Date(at).toISOString().slice(0, 19);
  addNext({ type: "once", runAt }, below(zones.length), from);
}
addNext({ type: "webhook" }, 0, start);

const anySchedule = () =>
  pick([
    () => fixed(pick(["09:30", "9:30", "09:31", "10:30", "00:00", "0:00"])),
    () => ({ type: "interval", everyMs: pick([1, 60_000, 59_000, 120_000]) }),
    () => ({
      type: "once",
      runAt: pick([
        "2026-05-01T10:00:00Z",
        "2026-05-01T10:00:00.000Z",
        "2026-05-01T12:00:00+02:00",
        "2026-05-01T12:00:00",
        "2026-05-01T10:00:01Z",
      ]),
    }),
    () => ({ type: "webhook" }),
  ])();
const same = [];
for (let i = 0; i < 800; i += 1) {
  const zone = pick([0, 9]);
  const [a, b] = [anySchedule(), anySchedule()];
  process.env.TZ = zones[zone];
  same.push([a, b, zone, Schedule.isSameSchedule(a, b)]);
}

const missed = [];
for (let i = 0; i < 200; i += 1) {
  const due = instant();
  const now = due + pick([between(-HOUR, HOUR), 10 * MINUTE, 10 * MINUTE + 1, 10 * MINUTE - 1]);
  const schedule = pick([fixed("09:00"), interval(), { type: "webhook" }]);
  missed.push([
    schedule,
    due,
    now,
    Schedule.isMissedFixedTimeRun(schedule, DateTime.makeUnsafe(due), DateTime.makeUnsafe(now)),
  ]);
}

const slot = [];
for (let i = 0; i < 500; i += 1) {
  const zone = pick(changing);
  const transition = pick(transitions[zone]);
  const schedule = random() < 0.05 ? interval() : fixed(timeNear(transition));
  process.env.TZ = zones[zone];
  const occurrence = Schedule.nextScheduledRunAt(
    schedule,
    zonedAt(nearTransition(transition), zone),
  );
  const now = millis(occurrence) + pick([0, -1, 1, 10 * MINUTE, 10 * MINUTE + 1, between(0, HOUR)]);
  slot.push([
    schedule,
    zone,
    now,
    millis(Schedule.currentFixedTimeSlot(schedule, zonedAt(now, zone))),
  ]);
}

const time = [
  "0:00", "00:00", "9:05", "09:05", "19:59", "20:00", "23:59", "24:00", "29:00", "30:00",
  "12:60", "12:5", "12:05 ", " 12:05", "\u00a012:05\ufeff", "\u008512:05", "12:05:00", "1205",
  "-1:00", "+1:00", "012:00", "", ":", "12:", ":30", "\u0661\u0662:00", "12 :00", "3:30",
].map((text) => [text, Schedule.parseTimeOfDay(text)]);

const lines = (rows) => `[\n${rows.map((row) => JSON.stringify(row)).join(",\n")}\n]`;
NodeFS.writeFileSync(
  out,
  `{"zones":${JSON.stringify(zones)},
"next":${lines(next)},
"same":${lines(same)},
"missed":${lines(missed)},
"slot":${lines(slot)},
"time":${lines(time)}}
`,
);
console.log(
  `schedule: ${next.length} next, ${same.length} same, ${missed.length} missed, ${slot.length} slot`,
);

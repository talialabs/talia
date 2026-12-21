// Records what Node, Effect and upstream's IdAllocator give for generated
// inputs. Run through regenerate.sh.
import * as fs from "node:fs";
import * as path from "node:path";

const out = process.argv[2];
const upstream = process.env.TALIA_UPSTREAM;
const core = `${upstream}/packages/provider-core`;
const load = (name) => import(`${core}/node_modules/effect/dist/${name}.js`);
const [Effect, DateTime, Duration, Option, Random, Schedule, Layer, SecureRandom] = await Promise.all(
  ["Effect", "DateTime", "Duration", "Option", "Random", "Schedule", "Layer", "crypto/SecureRandom"].map(load),
);
const { TestClock } = await load("testing/index");
const ids = await import(`${core}/src/server/IdAllocator.ts`);
const { randomUuidV4 } = await import(`${core}/src/server/randomUuid.ts`);

let state = 0x7a11a;
const random = () => {
  state = (state + 0x6d2b79f5) | 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const below = (n) => Math.floor(random() * n);
const pick = (list) => list[below(list.length)];
const many = (max, make) => Array.from({ length: below(max + 1) }, make);
const write = (name, rows) =>
  fs.writeFileSync(path.join(out, name), rows.map((row) => JSON.stringify(row)).join("\n") + "\n");
const orNull = (make) => {
  try {
    const value = make();
    return Number.isNaN(value) ? null : value;
  } catch {
    return null;
  }
};

// Dates: [text, DateTime.make ms, Date.parse ms in America/New_York].
const two = () => pick(["00", "01", "02", "09", "10", "12", "13", "23", "24", "25", "29", "30", "31", "32", "59", "60", String(below(100)).padStart(2, "0")]);
const year = () => pick([() => String(1900 + below(200)), () => `+${String(below(300000)).padStart(6, "0")}`,
  () => `-${String(below(3000)).padStart(6, "0")}`, () => String(below(10000)).padStart(4, "0"), () => String(below(100)), () => "275760", () => "-000000"])();
const isoText = () => {
  let text = year();
  if (below(8)) text += `-${two()}`;
  if (below(8)) text += `-${two()}`;
  if (below(4)) {
    text += `${pick(["T", "T", "T", "t", " "])}${two()}:${two()}`;
    if (below(3)) text += `:${two()}`;
    if (below(3) === 0) text += `.${String(below(10 ** (1 + below(10))))}`;
    text += pick(["", "Z", "Z", "z", "+02:00", "-05:30", "+0530", "+24:00", "+2", " GMT", "+01", "[Europe/Paris]", " UTC"]);
  }
  return text;
};
const words = ["Jan", "february", "Mar", "Apr", "May", "June", "Jul", "Aug", "Sept", "Oct", "Nov", "Dec", "Mon", "Tuesday", "Sat,",
  "AM", "PM", "am", "pm", "GMT", "UTC", "UT", "Z", "EST", "EDT", "CST", "PDT", "T", "at", "of", "x", "é"];
const pieces = () => pick([() => String(below(32)), () => String(below(3000)), () => two(), () => pick(words), () => pick(words),
  () => pick([" ", " ", " ", "-", "/", ",", ":", ".", "+", "(", ")", "  ", "\t", "::", "\u00a0", "T"]),
  () => `${two()}:${two()}`, () => `${two()}:${two()}:${two()}`, () => `${pick(["+", "-"])}${pick(["0000", "0530", "08", "8", "05:30", "123456", ""])}`])();
const legacyText = () => many(10, pieces).join(pick(["", " ", " "]));
const fixedDates = ["", "2024", "2024-01", "2024-01-02", "2024-01-02T03:04:05.006Z", "2024-01-02T03:04:05", "2024-01-02 03:04:05",
  "2024-03-10T02:30:00", "2024-11-03T01:30:00", "1/2", "May 5", "5 May 2024", "Tue, 15 Nov 1994 12:45:26 GMT",
  "Thu Jan 01 1970 00:00:00 GMT+0000 (Coordinated Universal Time)", "2024-1-5", "01/02/2024 3:04 pm", "today", "0", "12",
  "2024-02-31", "+275760-09-13T00:00:00.000Z", "+275760-09-13T00:00:00.001Z", "-271821-04-20T00:00:00Z", "2024-01-02T24:00:00Z",
  "2024-01-02T03:04:05.123456789Z", "12:00 2024-01-02", "2024-01-02T03:04-0500", "Invalid Date", "null", "9999-12-31T23:59:59.999Z"];
const dates = [...fixedDates];
while (dates.length < 1800) dates.push(isoText());
while (dates.length < 3600) dates.push(legacyText());
while (dates.length < 4200) {
  let text = [...(below(2) ? isoText() : new Date((random() - 0.5) * 4e12).toString())];
  text.splice(below(text.length + 1), below(2), ...pick([[], ["-"], ["+"], [" "], ["("], [":"], ["."], ["Z"], ["1"], ["a"]]));
  dates.push(text.join(""));
}
write("dates.jsonl", dates.map((text) => [
  text,
  orNull(() => Option.getOrThrow(DateTime.make(text)).epochMilliseconds),
  orNull(() => Date.parse(text)),
]));

// Formatting: [ms, formatIso].
const instants = [0, -1, 1, 8.64e15, -8.64e15, 253402300799999, 253402300800000, -62167219200000, -62167219200001, 951827696789];
while (instants.length < 400) instants.push(Math.trunc((random() - 0.5) * (below(3) ? 8e12 : 1.7e16)));
write("iso.jsonl", instants.map((ms) => [ms, DateTime.formatIso(DateTime.makeUnsafe(ms))]));

// Zones. [zone, ms, [y, m, d, h, min, s, ms, weekday]] and
// [zone, [y, m, d, h, min], disambiguation, ms].
const zones = ["UTC", "Europe/London", "America/New_York", "Australia/Lord_Howe", "Asia/Kolkata", "Asia/Kathmandu", "America/Santiago", "Pacific/Apia"];
const parts = (value) => {
  const p = DateTime.toParts(value);
  return [p.year, p.month, p.day, p.hour, p.minute, p.second, p.millisecond, p.weekDay];
};
write("zone_parts.jsonl", Array.from({ length: 300 }, () => {
  const zone = pick(zones);
  const ms = below(2 ** 31) * 1000 + below(1000);
  return [zone, ms, parts(DateTime.setZone(DateTime.makeUnsafe(ms), DateTime.zoneMakeNamedUnsafe(zone)))];
}));
const transitions = [[2024, 3, 10, 2], [2024, 11, 3, 1], [2024, 3, 31, 1], [2024, 10, 27, 1], [2024, 10, 6, 2], [2024, 4, 7, 1], [2024, 9, 8, 0], [2024, 4, 6, 23], [2011, 12, 30, 12]];
write("zone_wall.jsonl", Array.from({ length: 1500 }, () => {
  const zone = pick(zones);
  const [y, month, day, hour] = below(4) ? pick(transitions) : [2000 + below(40), 1 + below(12), 1 + below(28), below(24)];
  const wall = [y, month, day + pick([0, 0, 0, 0, 1, -1, 40]), hour + pick([0, 0, 0, 1, -1, 25]), pick([0, 15, 29, 30, 45, 59, 75])];
  const disambiguation = pick(["compatible", "earlier", "later"]);
  const value = DateTime.makeZoned(Date.UTC(wall[0], wall[1] - 1, wall[2], wall[3], wall[4]), {
    timeZone: zone, adjustForTimeZone: true, disambiguation,
  });
  return [zone, wall, disambiguation, Option.getOrThrow(value).epochMilliseconds];
}));

// Durations: [input, toMillis or null, format or null].
const units = ["nano", "nanos", "micro", "micros", "milli", "millis", "second", "seconds", "minute", "minutes", "hour", "hours", "day", "days", "week", "weeks", "month", "ms", "s", "Seconds"];
const decimal = () => pick([() => String(below(100)), () => String(below(100000000)), () => `-${below(1000)}`, () => `${below(100)}.${below(1000000000)}`,
  () => `0.000000${below(10000)}`, () => "1.", () => ".5", () => "1e3", () => "+1", () => "1.0000000000005"])();
const texts = ["Infinity", "-Infinity", "0 millis", "5 seconds", "1 week", "", "5", "5seconds", " 5 seconds", "5 seconds ", "5\t\nseconds"];
while (texts.length < 400) texts.push(`${decimal()}${pick([" ", " ", " ", "  ", ""])}${pick(units)}`);
const inputs = texts.map((t) => ["text", t]);
for (let i = 0; i < 200; i++) inputs.push(["millis", pick([below(1000), below(1e9), random() * 100, -below(1e6), random() * 1e7, below(100) * 86400000 + below(1000)])]);
for (let i = 0; i < 40; i++) inputs.push(["hrtime", [below(1000), below(2e9)]]);
write("durations.jsonl", inputs.map(([kind, input]) => {
  const duration = Duration.fromInput(input);
  if (Option.isNone(duration)) return [kind, input, null, null];
  const ms = Duration.toMillis(duration.value);
  return [kind, input, Number.isFinite(ms) ? ms : String(ms), Duration.format(duration.value)];
}));

// Seeded chance: [seed, doubles, ints in [-5, 1000], a shuffle of 0..19, uuids].
const run = (effect, seed) => Effect.runSync(effect.pipe(Random.withSeed(seed)));
write("random.jsonl", [0, 1, 0x12345678, 0xffffffff, 42, "", "talia", "a longer seed: é中😀 ".repeat(3)].map((seed) =>
  [seed, ...run(Effect.gen(function* () {
    const doubles = [];
    for (let i = 0; i < 600; i++) {
      const value = yield* Random.next;
      if (i < 20 || i % 37 === 0 || (i > 120 && i < 140)) doubles.push([i, value]);
    }
    const ints = [];
    for (let i = 0; i < 20; i++) ints.push(yield* Random.nextIntBetween(-5, 1000));
    const shuffled = yield* Random.shuffle(Array.from({ length: 20 }, (_, i) => i));
    const uuids = [];
    for (let i = 0; i < 5; i++) uuids.push(yield* randomUuidV4);
    return [doubles, ints, shuffled, uuids];
  }), seed)]));

// UUIDv7: [the time of each call, the uuid], the random bytes counting up
// from a start so that Rust can draw the same.
const v7 = await Effect.runPromise(Effect.gen(function* () {
  let drawn = 0;
  const secure = SecureRandom.make((size) => Uint8Array.from({ length: size }, () => (drawn++ * 151 + 7) & 0xff));
  const rows = [];
  for (const time of [1000, 1000, 1000, 1001, 999, 1001, 5000, 5000, 1_700_000_000_000, 1_700_000_000_000, 0]) {
    yield* TestClock.setTime(time);
    rows.push([time, yield* secure.uuidV7()]);
  }
  return rows;
}).pipe(Effect.provide(TestClock.layer())));
write("uuid_v7.jsonl", v7);

// Ids: [function, arguments, id].
const character = () => pick(["a", "Z", "0", "-", "_", ".", "!", "~", "*", "'", "(", ")", " ", ":", "/", "%", "?", "#", "@", "é", "中", "😀", "\n", '"']);
const word = () => many(8, character).join("");
const maybe = () => (below(2) ? word() : undefined);
const driver = () => pick(["claude", "codex", "opencode", "acp"]);
const derive = ids.derive;
const rows = [];
for (let i = 0; i < 12; i++) {
  const [a, b, c, ordinal] = [word(), word(), word(), below(1000)];
  const d = driver();
  const instance = maybe();
  const native = { driver: d, providerInstanceId: instance, nativeThreadId: a };
  const add = (name, args, value) => rows.push([name, args, value]);
  add("thread_from_provider_thread", [d, instance ?? null, a], derive.threadFromProviderThread(native));
  add("subagent_thread", [d, instance ?? null, a], derive.subagentThread(native));
  add("provider_thread", [d, instance ?? null, a], derive.providerThread(native));
  add("reimported_provider_thread", [a, b], ids.deriveReimportedProviderThread?.(a, b));
  add("pending_provider_thread", [d, a], derive.pendingProviderThread({ driver: d, attemptId: a }));
  add("shared_provider_session", [a], derive.providerSession({ providerInstanceId: a }));
  add("delegated_task_node", [a], derive.delegatedTaskNode({ commandId: a }));
  add("delegated_task_thread", [a], derive.delegatedTaskThread({ commandId: a }));
  add("delegated_task_message", [a], derive.delegatedTaskMessage({ commandId: a }));
  add("delegated_task_turn_item", [a], derive.delegatedTaskTurnItem({ commandId: a }));
  add("created_thread_turn_item", [a], derive.createdThreadTurnItem({ commandId: a }));
  add("run", [a, ordinal], derive.run({ threadId: a, ordinal }));
  add("run_attempt", [a, ordinal], derive.runAttempt({ runId: a, attemptOrdinal: ordinal }));
  add("root_node", [a], derive.rootNode({ runId: a }));
  add("root_node_attempt", [a, ordinal], derive.rootNodeAttempt({ runId: a, attemptOrdinal: ordinal }));
  add("user_turn_item", [a], derive.userTurnItem({ messageId: a }));
  add("run_signal_turn_item", [a, b], derive.runSignalTurnItem({ runId: a, signal: b }));
  add("provider_turn", [d, a], derive.providerTurn({ driver: d, nativeTurnId: a }));
  add("node_from_provider_item", [d, a], derive.nodeFromProviderItem({ driver: d, nativeItemId: a }));
  add("message_from_provider_item", [d, a], derive.messageFromProviderItem({ driver: d, nativeItemId: a }));
  add("turn_item_from_provider_item", [d, a], derive.turnItemFromProviderItem({ driver: d, nativeItemId: a }));
  add("approval_node", [a], derive.approvalNode({ requestId: a }));
  add("approval_turn_item", [a], derive.approvalTurnItem({ requestId: a }));

  // Allocated ids, with the UUID the same seed draws first.
  const allocate = (effect) => Effect.runPromise(Effect.gen(function* () {
    const allocator = yield* ids.IdAllocatorV2;
    return yield* effect(allocator.allocate);
  }).pipe(
    Effect.provide(ids.layer),
    Effect.provide(Layer.succeed(SecureRandom.SecureRandom, SecureRandom.make((size) => new Uint8Array(size)))),
    Random.withSeed(i),
  ));
  const uuid = run(randomUuidV4, i);
  const push = async (name, args, effect) => add(name, [...args, uuid], await allocate(effect));
  const [fixture, project, turn, request, method] = [maybe(), maybe(), maybe(), maybe(), maybe()];
  await push("command", [a, b], (x) => x.command({ fixtureName: a, commandName: b }));
  await push("raw_event", [a, method ?? null], (x) => x.rawEvent({ providerSessionId: a, method: method ?? null }));
  await push("project", [a], (x) => x.project({ fixtureName: a }));
  await push("thread", [fixture ?? null, project ?? null], (x) => x.thread({ fixtureName: fixture, projectId: project }));
  await push("message", [a, ordinal], (x) => x.message({ threadId: a, ordinal }));
  await push("provider_session", [a, b], (x) => x.providerSession({ providerInstanceId: a, threadId: b }));
  await push("runtime_request", [d, turn ?? null, request ?? null], (x) => x.runtimeRequest({ driver: d, providerTurnId: turn, nativeRequestId: request }));
  await push("context_handoff", [a, b, c], (x) => x.contextHandoff({ threadId: a, fromProviderInstanceId: b, toProviderInstanceId: c }));
  await push("context_transfer", [a, b, c], (x) => x.contextTransfer({ type: a, sourceThreadId: b, targetThreadId: c }));
  await push("plan", [a, d, turn ?? null], (x) => x.plan({ threadId: a, driver: d, runId: turn }));
  add("checkpoint_scope", [a, b], await allocate((x) => x.checkpointScope({ threadId: a, name: b })));
  add("checkpoint", [a, b], await allocate((x) => x.checkpoint({ checkpointScopeId: a, name: b })));
}
write("ids.jsonl", rows.filter((row) => row[2] !== undefined));

// Schedules: [name, the times of the steps in ms, the delays (null: done)].
const cap = (ms) => Schedule.modifyDelay(({ duration }) => Effect.succeed(Duration.min(duration, Duration.millis(ms))));
const floor = (ms) => Schedule.modifyDelay(({ duration }) => Effect.succeed(Duration.max(duration, Duration.millis(ms))));
const schedules = {
  spaced: Schedule.spaced("500 millis"),
  exponential: Schedule.exponential("100 millis"),
  capped: Schedule.exponential("1 second").pipe(cap(30_000)),
  floored: Schedule.exponential("1 second").pipe(cap(30_000), floor(5_000)),
  within: Schedule.exponential("1 second").pipe(cap(30_000), Schedule.upTo({ duration: "1 hour" })),
  times: Schedule.spaced("1 second").pipe(Schedule.upTo({ times: 3 })),
  jittered: Schedule.exponential("1 second").pipe(cap(30_000), Schedule.jittered),
  jitteredFirst: Schedule.exponential("1 second").pipe(Schedule.jittered, cap(30_000)),
};
const steps = [0, 100, 2000, 4000, 9000, 20000, 60000, 3_599_000, 3_600_000, 3_600_001, 3_700_000, 3_700_001];
const scheduleRows = [];
for (const [name, schedule] of Object.entries(schedules)) {
  const delays = await Effect.runPromise(Effect.gen(function* () {
    const step = yield* Schedule.toStep(schedule);
    const delays = [];
    for (const now of steps) {
      const result = yield* step(now, undefined).pipe(
        Effect.map(([, delay]) => Duration.toMillis(delay)),
        Effect.catchCause(() => Effect.succeed(null)),
      );
      delays.push(result);
      if (result === null) break;
    }
    return delays;
  }).pipe(Random.withSeed(7)));
  scheduleRows.push([name, steps, delays]);
}
write("schedules.jsonl", scheduleRows);

// Strings, as code units: [units, trim, trimStart, trimEnd, lower, upper,
// encodeURIComponent, encodeURI, [start, end, slice]].
const spaces = [9, 10, 11, 12, 13, 32, 0x85, 0xa0, 0x1680, 0x180e, 0x2000, 0x200a, 0x200b, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000, 0xfeff];
const unit = () => pick([() => pick(spaces), () => 32 + below(96), () => pick([0x3a3, 0x391, 0x3b1, 0x130, 0x49, 0xdf, 0x27, 0x2e, 0x301, 0xfb00, 0x1e9e]),
  () => 0xd800 + below(0x800), () => 0xd83d, () => 0xde00, () => below(0x3000), () => 0xff00 + below(0xf0)])();
const units16 = (text) => Array.from({ length: text.length }, (_, i) => text.charCodeAt(i));
write("strings.jsonl", Array.from({ length: 500 }, () => {
  const text = String.fromCharCode(...many(12, unit));
  const [start, end] = [below(20) - 8, below(3) ? below(20) - 8 : null];
  const encoded = (f) => { try { return f(text); } catch { return null; } };
  return [units16(text), units16(text.trim()), units16(text.trimStart()), units16(text.trimEnd()),
    units16(text.toLowerCase()), units16(text.toUpperCase()), encoded(encodeURIComponent), encoded(encodeURI),
    [start, end, units16(end === null ? text.slice(start) : text.slice(start, end))]];
}));

// decodeURIComponent: [text, result or null].
const escape = () => pick([() => "%", () => `%${below(256).toString(16).padStart(2, "0")}`, () => `%${pick(["C3", "E4", "F0", "ED", "C0", "F4"])}`,
  () => `%${(0x80 + below(64)).toString(16)}`, () => pick(["a", "é", "%2", "%G1", "+", "%2F", "%23", "%e4%b8%ad", "%F0%9F%98%80"])])();
write("decode.jsonl", Array.from({ length: 500 }, () => {
  const text = many(6, escape).join("");
  try { return [text, decodeURIComponent(text)]; } catch { return [text, null]; }
}));

// Every code point whose case changes: [code point, lower, upper].
const cases = [];
for (let cp = 0; cp <= 0x10ffff; cp++) {
  if (cp >= 0xd800 && cp <= 0xdfff) continue;
  const ch = String.fromCodePoint(cp);
  if (ch.toLowerCase() !== ch || ch.toUpperCase() !== ch) cases.push([cp, ch.toLowerCase(), ch.toUpperCase()]);
}
write("case.jsonl", cases);

// Collation: [left, right, plain, numeric, base] as -1, 0 or 1.
const letters = ["a", "A", "b", "B", "e", "é", "É", "e\u0301", "z", "Z", "ä", "ö", "ß", "ss", "æ", "ø", "0", "1", "2", "10", "007", "9",
  " ", "-", "_", ".", "/", ":", "'", "(", "#", "~", "\t", "\u00a0", "中", "一", "あ", "ア", "α", "Ω", "я", "😀", "🚀", "①", "²", "Ⅻ", "\u200b", "٣", "ａ", "İ", "i", "I"];
const name = () => many(5, () => pick(letters)).join("");
write("collate.jsonl", Array.from({ length: 2500 }, () => {
  const left = name();
  const right = below(3) ? name() : [...left].map((c) => (below(4) === 0 ? pick(letters) : below(4) === 0 ? c.toUpperCase() : c)).join("");
  return [left, right, Math.sign(left.localeCompare(right)), Math.sign(left.localeCompare(right, "en", { numeric: true })),
    Math.sign(new Intl.Collator(undefined, { sensitivity: "base" }).compare(left, right))];
}));

// TestClock: tasks that sleep in turn, and the order and time each sleep ends
// while the clock is moved. [tasks' delays, moves, [task, step, time]].
const clockRows = [];
for (let round = 0; round < 40; round++) {
  const tasks = Array.from({ length: 2 + below(5) }, () => Array.from({ length: 1 + below(4) }, () => pick([1, 5, 10, 10, 20, 25, 100])));
  const moves = Array.from({ length: 1 + below(4) }, () => pick([1, 9, 10, 25, 40, 300]));
  const log = await Effect.runPromise(Effect.gen(function* () {
    const log = [];
    for (const [task, delays] of tasks.entries()) {
      yield* Effect.forkChild(Effect.gen(function* () {
        for (const [step, delay] of delays.entries()) {
          yield* Effect.sleep(Duration.millis(delay));
          log.push([task, step, yield* Effect.clockWith((clock) => clock.currentTimeMillis)]);
        }
      }), { startImmediately: true });
    }
    for (const move of moves) yield* TestClock.adjust(Duration.millis(move));
    return log;
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer())));
  clockRows.push([tasks, moves, log]);
}
write("clock.jsonl", clockRows);

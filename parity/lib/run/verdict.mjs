// From the two sides' records to what passed, and from that to the status of
// the rows of the list.
import { applyIgnored, createComparison, describeDifference, withoutKnown } from "./compare.mjs";
import { createNormalizer } from "./normalize.mjs";

const scopeOf = (record) =>
  record.scope ??
  (record.kind === "http"
    ? `http:${record.request.method} ${record.request.path}`
    : record.tag
      ? `${record.kind}:${record.tag}`
      : `${record.kind}:${record.label}`);

function normalizerOf(side) {
  const normalizer = createNormalizer({ ...side, literals: new Set([side.head]) });
  normalizer.learn(side.records.map((record) => record.value));
  return normalizer;
}

/** Whether the target lacks the thing altogether, rather than doing it differently. */
function isMissing(expected, actual) {
  if (actual.missing) return true;
  if (expected.kind === "http") return actual.value.status === 404 && expected.value.status !== 404;
  if (expected.kind === "event") return actual.value.length === 0 && expected.value.length > 0;
  return false;
}

/**
 * One step per record of the reference side, plus the ones only the target has:
 * `{label, rows, status, detail}` with status `pass`, `fail`, `missing` or
 * `unreached`.
 */
export function judge(reference, target, ignored, { rules: known = [], used = new Set() } = {}) {
  const comparison = createComparison(normalizerOf(reference), normalizerOf(target));
  const byLabel = new Map(target.records.map((record) => [record.label, record]));
  const steps = [];
  for (const expected of reference.records) {
    const actual = byLabel.get(expected.label);
    byLabel.delete(expected.label);
    const step = { label: expected.label, rows: expected.rows, request: expected.request };
    if (!actual) {
      // Event records and tables the target lacks are a finding; a step its
      // run never got to is not.
      const state = expected.kind === "event" || expected.kind === "db";
      steps.push(
        state && !target.error
          ? { ...step, status: expected.kind === "event" ? "missing" : "fail", detail: "nothing on the target" }
          : { ...step, status: "unreached", detail: "the target's run stopped before this step" },
      );
      continue;
    }
    const scope = scopeOf(expected);
    let left = applyIgnored(ignored, scope, expected.value);
    let right = applyIgnored(ignored, scope, actual.value);
    left = withoutKnown(known, scope, left, right, used);
    if (expected.unordered) right = comparison.alignRows(left, right);
    const difference = comparison.difference(left, right);
    if (!difference) steps.push({ ...step, status: "pass" });
    else {
      steps.push({
        ...step,
        status: isMissing(expected, actual) ? "missing" : "fail",
        detail: describeDifference(difference),
      });
    }
  }
  // Event types a client is told of but no server stores have no rows to
  // compare, so the streams that carried them stand for them.
  const stored = new Set(reference.records.filter((record) => record.kind === "event").flatMap((record) => record.rows));
  for (const [index, record] of reference.records.entries()) {
    if (record.kind !== "stream" || steps[index].status !== "pass") continue;
    for (const item of record.value.items) {
      const row = item.kind === "event" && `event:${item.event.type}`;
      if (row && !stored.has(row) && !steps[index].rows.includes(row)) steps[index].rows = [...steps[index].rows, row];
    }
  }
  for (const extra of byLabel.values()) {
    // An event type with no events upstream.
    if (extra.kind === "event" && extra.value.length === 0) continue;
    steps.push({ label: extra.label, rows: extra.rows, status: "fail", detail: "upstream has no such step" });
  }
  return steps;
}

// ---- Rows of the list.

const RANK = { pass: 1, fail: 2, missing: 3 };

const routePattern = (name) => {
  const [method, path] = name.split(" ");
  const source = path
    .replaceAll(/[.+?^${}()|[\]\\]/g, "\\$&")
    .replaceAll(/:\w+/g, "[^/]+")
    .replaceAll("*", ".*");
  return {
    name,
    method,
    pattern: new RegExp(`^${source.startsWith("/") ? "" : "/"}${source}$`),
    // Among the routes that match, the one that says most.
    weight: path.replaceAll(/:\w+|\*/g, "").length,
  };
};

export function httpRouter(rows) {
  const routes = rows.filter((row) => row.kind === "http").map((row) => routePattern(row.name));
  return ({ method, path }) => {
    const [pathname] = path.split("?");
    const found = routes
      .filter((route) => (route.method === method || route.method === "*") && route.pattern.test(pathname))
      .sort((a, b) => b.weight - a.weight)[0];
    return found && `http:${found.name}`;
  };
}

/** Folds the steps of one scenario into `statuses`, row id by row id. */
export function collect(statuses, { steps, covers, passed, route }) {
  const set = (row, status) => {
    if ((RANK[status] ?? 0) > (RANK[statuses.get(row)] ?? 0)) statuses.set(row, status);
  };
  for (const step of steps) {
    if (!(step.status in RANK)) continue;
    for (const row of step.rows) set(row, step.status);
    const served = step.request && route(step.request);
    if (served) set(served, step.status);
  }
  for (const row of covers) set(row, passed ? "pass" : "fail");
}

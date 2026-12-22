// Comparing upstream's answers with the target's, and the fields that are not
// compared (`ignored.tsv`).
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { PARITY } from "../table.mjs";

export const IGNORED = join(PARITY, "ignored.tsv");

/** Rows of `ignored.tsv`: scope, path and reason. A row without a reason is an error. */
export function readIgnored(file = IGNORED) {
  return readFileSync(file, "utf8")
    .split("\n")
    .filter((line) => line !== "" && !line.startsWith("#"))
    .map((line) => {
      const [scope, path, reason] = line.split("\t");
      if (!scope || !path || !reason?.trim()) throw new Error(`${file}: needs scope, path and reason: ${line}`);
      return { scope: scopePattern(scope), path: path.split("."), reason };
    });
}

const scopePattern = (scope) =>
  new RegExp(`^${scope.replaceAll(/[.+?^${}()|[\]\\]/g, "\\$&").replaceAll("*", ".*")}$`);

/** `*` is one segment of a path, `**` any number of them. */
function pathMatches(pattern, path, i = 0, j = 0) {
  if (i === pattern.length) return j === path.length;
  if (pattern[i] === "**") {
    for (let k = j; k <= path.length; k++) if (pathMatches(pattern, path, i + 1, k)) return true;
    return false;
  }
  return j < path.length && (pattern[i] === "*" || pattern[i] === path[j]) && pathMatches(pattern, path, i + 1, j + 1);
}

/** `value` with every ignored field replaced; the field itself stays. */
export function applyIgnored(rules, scope, value) {
  const applying = rules.filter((rule) => rule.scope.test(scope));
  if (applying.length === 0) return value;
  const walk = (inner, path) => {
    if (path.length > 0 && applying.some((rule) => pathMatches(rule.path, path))) return "<ignored>";
    if (Array.isArray(inner)) return inner.map((item, index) => walk(item, [...path, String(index)]));
    if (inner === null || typeof inner !== "object") return inner;
    return Object.fromEntries(Object.entries(inner).map(([key, item]) => [key, walk(item, [...path, key])]));
  };
  return walk(value, []);
}

/**
 * `expected` without the fields `known.tsv` says the target has not: they are
 * compared again once it has them. `used` is told the rules that left one out.
 */
export function withoutKnown(rules, scope, expected, actual, used) {
  const applying = rules.filter((rule) => rule.scope.test(scope));
  if (applying.length === 0) return expected;
  const walk = (left, right, path) => {
    if (Array.isArray(left)) return left.map((item, index) => walk(item, right?.[index], [...path, String(index)]));
    if (left === null || typeof left !== "object" || right === null || typeof right !== "object") return left;
    return Object.fromEntries(
      Object.entries(left)
        .filter(([key]) => {
          const rule = !(key in right) && applying.find((each) => pathMatches(each.path, [...path, key]));
          if (rule) used.add(rule);
          return !rule;
        })
        .map(([key, item]) => [key, walk(item, right[key], [...path, key])]),
    );
  };
  return walk(expected, actual, []);
}

const ABSENT = Symbol("absent");

/**
 * One pair of sides. The mapping between their ids accumulates over all the
 * comparisons of a scenario, in the order they are made.
 */
export function createComparison(upstream, target) {
  const forward = new Map();
  const backward = new Map();

  const bound = (kind, a, b) => forward.get(`${kind}:${a}`) === b && backward.get(`${kind}:${b}`) === a;
  const bind = (kind, a, b) => {
    const from = `${kind}:${a}`;
    const to = `${kind}:${b}`;
    if (!forward.has(from) && !backward.has(to)) {
      forward.set(from, b);
      backward.set(to, a);
    }
    return forward.get(from) === b && backward.get(to) === a;
  };

  const sketch = (normalizer, value) => {
    if (typeof value === "string") return normalizer.string(value).template;
    if (typeof value === "number") return normalizer.number(value);
    if (Array.isArray(value)) return value.map((item) => sketch(normalizer, item));
    if (value === null || typeof value !== "object") return value;
    return Object.fromEntries(
      Object.entries(value)
        .map(([key, item]) => [normalizer.string(key).template, sketch(normalizer, item)])
        .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
    );
  };

  /** How many of the two strings' ids are already known to correspond. */
  const affinity = (a, b) => {
    const left = upstream.string(a);
    const right = target.string(b);
    if (left.template !== right.template) return -1;
    let known = 0;
    for (const [index, [kind, id]] of left.ids.entries()) {
      const other = right.ids[index][1];
      if (bound(kind, id, other)) known += 1;
      else if (forward.has(`${kind}:${id}`) || backward.has(`${kind}:${other}`)) return -1;
    }
    return known;
  };

  /**
   * Puts `actual` in the order that corresponds to `expected`: for sets, whose
   * order says nothing. Entries are matched by shape and by the ids known so far.
   */
  const align = (expected, actual, textOf) => {
    const rest = actual.map((value) => ({ value, shape: JSON.stringify(sketch(target, value)) }));
    const paired = expected.map((value) => {
      const shape = JSON.stringify(sketch(upstream, value));
      let best = -1;
      let score = -1;
      for (const [index, candidate] of rest.entries()) {
        if (candidate.shape !== shape) continue;
        const found = affinity(textOf(value), textOf(candidate.value));
        if (found > score) [best, score] = [index, found];
      }
      return best < 0 ? undefined : rest.splice(best, 1)[0].value;
    });
    const leftover = rest.map((entry) => entry.value);
    for (const [index, value] of paired.entries()) {
      if (value === undefined && leftover.length > 0) paired[index] = leftover.shift();
    }
    return [...paired.filter((value) => value !== undefined), ...leftover];
  };

  const shown = (normalizer, value) => (value === ABSENT ? ABSENT : sketch(normalizer, value));
  const differ = (path, expected, actual, note) => ({
    path,
    expected: shown(upstream, expected),
    actual: shown(target, actual),
    note,
  });

  /** The first place two JSON values differ, or `null`. Object key order does not count. */
  const difference = (expected, actual, path = "$") => {
    if (expected === ABSENT || actual === ABSENT) return differ(path, expected, actual);
    if (typeof expected === "string" && typeof actual === "string") {
      const left = upstream.string(expected);
      const right = target.string(actual);
      if (left.template !== right.template) return differ(path, expected, actual);
      for (const [index, [kind, id]] of left.ids.entries()) {
        if (!bind(kind, id, right.ids[index][1])) {
          return differ(path, expected, actual, `a different ${kind} than the one that stood here before`);
        }
      }
      return null;
    }
    if (typeof expected === "number" && typeof actual === "number") {
      return upstream.number(expected) === target.number(actual) ? null : differ(path, expected, actual);
    }
    if (expected === actual) return null;
    const objects = expected && actual && typeof expected === "object" && typeof actual === "object";
    if (!objects || Array.isArray(expected) !== Array.isArray(actual)) return differ(path, expected, actual);
    if (Array.isArray(expected)) {
      for (let index = 0; index < Math.min(expected.length, actual.length); index++) {
        const found = difference(expected[index], actual[index], `${path}[${index}]`);
        if (found) return found;
      }
      if (expected.length === actual.length) return null;
      const index = Math.min(expected.length, actual.length);
      return differ(
        `${path} (${expected.length} items upstream, ${actual.length} on the target), item [${index}]`,
        index < expected.length ? expected[index] : ABSENT,
        index < actual.length ? actual[index] : ABSENT,
      );
    }
    // Keys may be ids (records by thread id), so they are paired like a set.
    const keys = Object.keys(expected);
    const others = align(keys, Object.keys(actual), (key) => key);
    const byTemplate = new Map(others.map((key) => [key, target.string(key).template]));
    for (const key of keys) {
      const template = upstream.string(key).template;
      const match = others.find((other) => byTemplate.get(other) === template && affinity(key, other) >= 0);
      if (match === undefined) return differ(`${path}.${template}`, expected[key], ABSENT);
      byTemplate.delete(match);
      const found =
        difference(key, match, `${path}.${template} (the key)`) ??
        difference(expected[key], actual[match], `${path}.${template}`);
      if (found) return found;
    }
    const extra = others.find((other) => byTemplate.has(other));
    return extra === undefined ? null : differ(`${path}.${target.string(extra).template}`, ABSENT, actual[extra]);
  };

  return {
    difference,
    /** For rows whose order says nothing. */
    alignRows: (expected, actual) => align(expected, actual, (row) => JSON.stringify(row)),
  };
}

export function describeDifference({ path, expected, actual, note }) {
  const show = (value) => {
    if (value === ABSENT) return "nothing";
    const text = JSON.stringify(value) ?? String(value);
    return text.length > 160 ? `${text.slice(0, 157)}...` : text;
  };
  return `${path}: upstream ${show(expected)}, target ${show(actual)}${note ? ` (${note})` : ""}`;
}

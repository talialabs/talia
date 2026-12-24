// What a person sees of each row in one change: when it first and last differs, how far it goes
// and how visible it is. Both sides' frames are read by this one rule.

const EPSILON = { top: 0.25, opacity: 0.01 };

/** Each row's series over the frames; a row on its way out is a series of its own. */
export function series(frames) {
  const names = new Map();
  for (const frame of frames) {
    for (const one of frame.rows) {
      const name = one.ghost ? `${one.row} (leaving)` : one.row;
      if (!names.has(name)) names.set(name, { row: one.row, ghost: one.ghost });
    }
  }
  const out = [];
  const last = frames.at(-1)?.rows ?? [];
  for (const [name, { row, ghost }] of names) {
    const left = !last.some((one) => one.row === row && !one.ghost);
    // A row that leaves is one series: the row until it goes, then what is still seen of it.
    if (left && !ghost && names.has(`${row} (leaving)`)) continue;
    const points = frames.map((frame) => {
      const one =
        frame.rows.find((it) => it.row === row && it.ghost === ghost) ??
        (left && ghost ? frame.rows.find((it) => it.row === row) : undefined);
      return { at: frame.at, top: one ? one.top : null, opacity: one ? one.opacity : 0 };
    });
    // One that goes is called the same on both sides, also where a side only drops it. Beside a row
    // that stays, what is left at its old place fades there.
    const called = left ? `${row} (leaving)` : ghost ? `${row} (old place)` : name;
    out.push({ name: called, row, ghost, points });
  }
  return out;
}

const differs = (a, b) =>
  Math.abs(a.opacity - b.opacity) > EPSILON.opacity ||
  (a.top !== null && b.top !== null && a.opacity + b.opacity > 0 && Math.abs(a.top - b.top) > EPSILON.top);

/** One line of the table, or nothing for a row that stays as it is. */
export function change({ name, row, ghost, points }, before) {
  // What is left at an old place starts as the row that stood there.
  const start = ghost ? (before.get(row) ?? points[0]) : points[0];
  const end = points.at(-1);
  const after = points.slice(1);
  if (ghost && after.every((one) => one.opacity <= EPSILON.opacity)) return undefined;
  const first = after.findIndex((one) => differs(one, start));
  if (first < 0) return undefined;
  let last = after.length - 1;
  while (last > 0 && !differs(after[last - 1], end)) last--;
  const tops = [start, ...after].filter((one) => one.top !== null && one.opacity > 0).map((one) => one.top);
  const seen = after.filter((one) => one.opacity > EPSILON.opacity);
  return {
    name,
    first: after[first].at,
    last: after[last].at,
    far: tops.length ? Math.max(...tops) - Math.min(...tops) : 0,
    from: start.opacity,
    to: end.opacity,
    seenFrom: seen.length ? seen[0].at : null,
  };
}

export function table(frames) {
  const all = series(frames);
  const before = new Map(all.filter((one) => !one.ghost).map((one) => [one.row, one.points[0]]));
  return all.map((one) => change(one, before)).filter(Boolean);
}

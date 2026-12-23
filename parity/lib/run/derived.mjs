// For a scenario with a delegated task: the task's thread is named by chance, and
// the ids of its runs, nodes and provider threads are hashes of that name. They
// are no uuids, so nothing would pair them up. Such a scenario says why in
// `derived`, and then each hash is a hole like any id: one of ours for one of
// upstream's, everywhere.
const COLON = "(?::|%(?:25)*3A)";
const DERIVED = new RegExp(`((?:node${COLON}run|run-attempt|provider-thread)${COLON})([A-Za-z0-9_-]{22})(?![A-Za-z0-9_-])`, "g");

/** The records of a side as they are compared. */
export function derived(side) {
  const names = new Map();
  const name = (hash) => {
    if (!names.has(hash)) names.set(hash, `00000000-0000-4000-8000-${String(names.size).padStart(12, "0")}`);
    return names.get(hash);
  };
  const text = JSON.stringify(side.records).replaceAll(DERIVED, (_, prefix, hash) => prefix + name(hash));
  return { ...side, records: JSON.parse(text) };
}

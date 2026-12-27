// Keys that a newer upstream has and the pinned one does not, as `additions` in
// tools/contracts-export/roots.json. Each goes when the pin has it.

/** The key, the one it stands after, and whether the objects that have this one are meant. */
const ADDITIONS = [
  { key: "deleteOldToolCalls", after: "storageCleanupRun", among: () => true },
  { key: "deleteOldToolCalls", after: "fastWorktreeCheckout", among: (keys) => !keys.includes("storageCleanupRun") },
  { key: "outputExpired", after: "outputOmitted", among: (keys) => keys.includes("toolSurface") },
];

/** A key that may be absent and otherwise is a boolean. Off and absent are the same, so it has no default. */
const isOptionalBoolean = (node) => node.t === "boolean" && node.o === 1 && Object.keys(node).length === 3;

/** Adds them to `nodes` where they are missing. */
export function addNewerKeys(nodes) {
  const flag = nodes.findIndex(isOptionalBoolean);
  if (flag === -1) throw new Error("schema-ast: no node is an optional boolean");
  for (const { key, after, among } of ADDITIONS) {
    let found = 0;
    for (const node of nodes) {
      const keys = (node.p ?? []).map(([name]) => name);
      const at = keys.indexOf(after);
      if (at === -1 || !among(keys)) continue;
      found += 1;
      if (!keys.includes(key)) node.p.splice(at + 1, 0, [key, flag]);
    }
    if (found === 0) throw new Error(`schema-ast: nothing has ${after}`);
  }
}

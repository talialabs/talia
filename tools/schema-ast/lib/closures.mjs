// Reads the variables a function closes over, through V8's inspector. The
// exporter needs them because a check or a transformation is a JavaScript
// function: the constants it was built with are only in its closure.
import { Session } from "node:inspector/promises";

const session = new Session();
let connected = false;

async function properties(objectId) {
  const out = await session.post("Runtime.getProperties", { objectId, ownProperties: true });
  return out;
}

async function valueOf(remote) {
  if (remote.objectId === undefined) {
    if (remote.unserializableValue !== undefined) return Number(remote.unserializableValue);
    return remote.value;
  }
  await session.post("Runtime.callFunctionOn", {
    objectId: remote.objectId,
    functionDeclaration: "function () { globalThis.__taliaGot = this; }",
  });
  const got = globalThis.__taliaGot;
  delete globalThis.__taliaGot;
  return got;
}

/** The named variables `fn` closes over, innermost scope first. */
export async function captures(fn, names) {
  if (!connected) {
    session.connect();
    connected = true;
  }
  globalThis.__taliaFn = fn;
  const { result } = await session.post("Runtime.evaluate", { expression: "globalThis.__taliaFn" });
  delete globalThis.__taliaFn;
  const internal = (await properties(result.objectId)).internalProperties ?? [];
  const scopes = internal.find((p) => p.name === "[[Scopes]]");
  const found = new Map();
  if (scopes !== undefined) {
    const list = (await properties(scopes.value.objectId)).result;
    for (const scope of list) {
      if (scope.value?.objectId === undefined || /^Global/.test(scope.value.description ?? "")) continue;
      for (const variable of (await properties(scope.value.objectId)).result) {
        if (!names.includes(variable.name) || found.has(variable.name) || variable.value === undefined) continue;
        found.set(variable.name, await valueOf(variable.value));
      }
    }
  }
  const missing = names.filter((name) => !found.has(name));
  if (missing.length > 0) throw new Error(`schema-ast: ${missing.join(", ")} not found in the closure of ${fn}`);
  return Object.fromEntries(found);
}

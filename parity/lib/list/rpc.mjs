// One row per method of upstream's WebSocket RPC group.
import * as Contracts from "@t3tools/contracts";

import { rel, ts } from "./program.mjs";
import { usedBy } from "./refs.mjs";

const TABLES = [
  ["packages/contracts/src/rpc.ts", "WS_METHODS"],
  ["packages/contracts/src/orchestrationV2.ts", "ORCHESTRATION_V2_WS_METHODS"],
];

export function rpcRows({ server, web }) {
  const keys = new Map();
  for (const [file, table] of TABLES) {
    let object = server.declaration(file, table).initializer;
    while (ts.isAsExpression(object)) object = object.expression;
    for (const property of object.properties) {
      keys.set(property.initializer.text, { file, node: property.name });
    }
  }
  return [...Contracts.WsRpcGroup.requests.keys()].map((tag) => {
    const key = keys.get(tag);
    if (!key) throw new Error(`no constant names the method ${tag}`);
    const file = server.sourceFile(key.file).fileName;
    const inServer = server.references(file, key.node.getStart());
    const defined = inServer
      .filter((ref) => rel(ref.file).startsWith("packages/contracts/") && isRpcMake(ref.node))
      .map((ref) => server.at(ref.node));
    const uses = inServer.filter((ref) => rel(ref.file).startsWith("apps/server/src/"));
    const handlers = uses.filter((ref) => isHandler(ref.node));
    const seeds = web
      .references(file, key.node.getStart())
      .filter((ref) => !rel(ref.file).startsWith("packages/contracts/"));
    return {
      kind: "rpc",
      name: tag,
      defined: defined.length > 0 ? defined : [server.at(key.node)],
      handled: (handlers.length > 0 ? handlers : uses.slice(0, 2)).map((ref) => server.at(ref.node)),
      usedBy: usedBy(web, seeds),
    };
  });
}

/** `[X]: (input) => ...`. The scope and metrics tables map the key to a name. */
function isHandler(node) {
  const computed = node.parent.parent;
  if (!ts.isComputedPropertyName(computed)) return false;
  const value = computed.parent.initializer;
  return Boolean(value && (ts.isFunctionLike(value) || ts.isCallExpression(value)));
}

/** Whether the reference is the first argument of `Rpc.make(...)`. */
function isRpcMake(node) {
  const access = node.parent;
  const call = access.parent;
  return ts.isCallExpression(call) && call.expression.getText() === "Rpc.make" && call.arguments[0] === access;
}

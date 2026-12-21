// One row per HTTP route: the endpoints of upstream's `EnvironmentHttpApi`,
// the routes its server adds by hand, and the MCP transport.
import * as Contracts from "@t3tools/contracts";
import * as HttpApi from "effect/http-api/HttpApi";

import { nodeAt, rel, ts } from "./program.mjs";
import { constantString, usedBy } from "./refs.mjs";

const SERVER = "apps/server/src/";

// Listeners that are not part of the server talia replaces.
const NOT_SERVED = new Map([
  ["apps/server/src/cloud/CliTokenManager.ts", "the CLI's own temporary sign-in listener"],
]);

export function httpRows({ server, web, webLiterals }) {
  const declared = new Map();
  const handlers = new Map();
  const raw = [];
  server.forEachNode("", (node) => {
    if (!ts.isCallExpression(node)) return;
    const file = rel(node.getSourceFile().fileName);
    const callee = node.expression.getText();
    const endpoint = /^HttpApiEndpoint\.(\w+)$/.exec(callee);
    if (endpoint && node.arguments.length >= 2) {
      const name = constantString(server.checker, node.arguments[0]);
      const route = constantString(server.checker, node.arguments[1]);
      declared.set(`${name} ${route}`, node);
    } else if (callee === "HttpApiBuilder.group") {
      const group = constantString(server.checker, node.arguments[1]);
      collectHandlers(server, node, group, handlers);
    } else if (file.startsWith(SERVER) && /^(HttpRouter|router)\.(add|route)$/.test(callee)) {
      if (NOT_SERVED.has(file)) return;
      const method = constantString(server.checker, node.arguments[0]);
      const route = constantString(server.checker, node.arguments[1]);
      // `HttpRouter.add` inside a helper that takes its path as a parameter
      // would be missed silently; fail instead.
      if (!method || !route) throw new Error(`cannot read the route at ${server.at(node)}`);
      raw.push({ method, route, node });
    } else if (file.startsWith(SERVER) && callee === "McpServer.layerHttp") {
      const path = node.arguments[0].properties.find((p) => p.name.getText() === "path");
      const route = constantString(server.checker, path.initializer);
      raw.push({ method: "*", route, node });
    }
  });

  const endpoints = [];
  HttpApi.reflect(Contracts.EnvironmentHttpApi, {
    onGroup: () => {},
    onEndpoint: ({ group, endpoint }) => {
      endpoints.push({ group: group.identifier, name: endpoint.identifier, method: endpoint.method, route: endpoint.path });
    },
  });

  const clientAccess = endpointAccesses(web);
  const rows = endpoints.map(({ group, name, method, route }) => {
    const node = declared.get(`${name} ${route}`);
    const prefix = route.split("/:")[0];
    const literals = prefix.split("/").length > 2 ? webLiterals(route).concat(prefix === route ? [] : webLiterals(prefix)) : [];
    return {
      kind: "http",
      name: `${method} ${route}`,
      defined: node ? [server.at(node)] : [],
      handled: (handlers.get(`${group}.${name}`) ?? []).map((n) => server.at(n)),
      usedBy: usedBy(web, [...(clientAccess.get(`${group}.${name}`) ?? []), ...literals]),
    };
  });

  for (const { method, route, node } of raw) {
    const literal = route.replace(/\/?\*$/, "").split("/:")[0];
    rows.push({
      kind: "http",
      name: `${method} ${route}`,
      defined: [server.at(node)],
      handled: [server.at(node)],
      usedBy: literal ? usedBy(web, webLiterals(literal), { depth: 0 }) : [],
    });
  }
  return rows;
}

function collectHandlers(server, groupCall, group, handlers) {
  const walk = (node) => {
    if (
      ts.isCallExpression(node) &&
      ts.isPropertyAccessExpression(node.expression) &&
      /^handle(Raw)?$/.test(node.expression.name.text)
    ) {
      const name = constantString(server.checker, node.arguments[0]);
      const key = `${group}.${name}`;
      handlers.set(key, [...(handlers.get(key) ?? []), node.arguments[0]]);
    }
    ts.forEachChild(node, walk);
  };
  walk(groupCall);
}

/** `client.auth.session(...)`: references by `group.endpoint`. */
function endpointAccesses(web) {
  const found = new Map();
  for (const prefix of ["apps/web/src/", "packages/client-runtime/src/"]) {
    web.forEachNode(prefix, (node, file) => {
      if (!ts.isPropertyAccessExpression(node) || !ts.isPropertyAccessExpression(node.expression)) return;
      const key = `${node.expression.name.text}.${node.name.text}`;
      const pos = node.name.getStart(file);
      const ref = { file: file.fileName, pos, node: nodeAt(file, pos) };
      found.set(key, [...(found.get(key) ?? []), ref]);
    });
  }
  return found;
}

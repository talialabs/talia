// One row per tool of upstream's MCP server.
import * as fs from "node:fs";
import * as path from "node:path";

import { UPSTREAM } from "../upstream.mjs";
import { rel, ts } from "./program.mjs";
import { usedBy } from "./refs.mjs";

const TOOLKITS = "apps/server/src/mcp/toolkits";

/** Tool names, read from the toolkits themselves. */
async function toolNames() {
  const names = new Set();
  for (const entry of fs.readdirSync(path.join(UPSTREAM, TOOLKITS), { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const file = `${TOOLKITS}/${entry.name}/tools.ts`;
    if (!fs.existsSync(path.join(UPSTREAM, file))) continue;
    for (const value of Object.values(await import(`upstream:${file}`))) {
      // A toolkit is an Effect, so a function object.
      if (value?.tools) {
        for (const name of Object.keys(value.tools)) names.add(name);
      }
    }
  }
  return names;
}

export async function mcpRows({ server, web, webLiterals }) {
  const names = await toolNames();
  const declared = new Map();
  const handlers = new Map();
  server.forEachNode("apps/server/src/mcp/", (node) => {
    if (ts.isCallExpression(node) && /^Tool\.(make|dynamic)$/.test(node.expression.getText())) {
      const [name] = node.arguments;
      if (name && ts.isStringLiteralLike(name)) declared.set(name.text, node);
      return;
    }
    const isMember =
      (ts.isPropertyAssignment(node) || ts.isShorthandPropertyAssignment(node) || ts.isMethodDeclaration(node)) &&
      ts.isObjectLiteralExpression(node.parent) &&
      names.has(node.name.getText());
    if (isMember) {
      const name = node.name.getText();
      handlers.set(name, [...(handlers.get(name) ?? []), node]);
    }
  });
  const undeclared = [...declared.keys()].filter((name) => !names.has(name));
  if (undeclared.length > 0) throw new Error(`tools in no toolkit: ${undeclared.join(", ")}`);

  return [...names].sort().map((name) => {
    const tool = declared.get(name);
    let handled = handlers.get(name) ?? [];
    // Tools answered by hand are registered through their constant.
    if (handled.length === 0 && tool) {
      const constant = enclosingConstant(tool);
      if (constant) {
        handled = server
          .references(tool.getSourceFile().fileName, constant.getStart())
          .filter((ref) => rel(ref.file) === "apps/server/src/mcp/McpHttpServer.ts")
          .filter((ref) => !ts.isImportSpecifier(ref.node.parent))
          .map((ref) => ref.node);
      }
    }
    return {
      kind: "mcp",
      name,
      defined: tool ? [server.at(tool)] : [],
      handled: handled.slice(0, 2).map((node) => server.at(node)),
      usedBy: usedBy(web, webLiterals(name)),
    };
  });
}

function enclosingConstant(node) {
  for (let current = node; current.parent; current = current.parent) {
    if (ts.isVariableDeclaration(current)) return current.name;
  }
  return undefined;
}

// One row per command type the orchestrator or the project service takes, and
// one per stored event type.
import { rel, ts } from "./program.mjs";
import { isReturned, isTest, isTypeProperty, literalIndex, usedBy } from "./refs.mjs";

const SERVER = "apps/server/src/";

/** The values of the `type` property of an exported type alias. */
function typeLiterals(server, file, alias) {
  const node = server.declaration(file, alias);
  const type = server.checker.getDeclaredTypeOfSymbol(server.checker.getSymbolAtLocation(node.name));
  const members = type.isUnion() ? type.types : [type];
  const out = new Set();
  for (const member of members) {
    const property = member.getProperty("type");
    const value = server.checker.getTypeOfSymbolAtLocation(property, node);
    for (const literal of value.isUnion() ? value.types : [value]) out.add(literal.value);
  }
  return out;
}

// A case that only says which thread a command belongs to.
function isRouting(node) {
  if (!ts.isCaseClause(node.parent)) return false;
  const clauses = node.parent.parent.clauses;
  const clause = clauses.slice(clauses.indexOf(node.parent)).find((c) => c.statements.length > 0);
  return Boolean(clause && /^return command\.\w*[tT]hreadId;$/.test(clause.statements[0].getText()));
}

const first = (server, refs, limit) => refs.slice(0, limit).map((ref) => server.at(ref.node));

export function commandRows({ server, web, serverLiterals, webLiterals }) {
  const types = [
    ...typeLiterals(server, "packages/contracts/src/orchestrationV2.ts", "OrchestrationV2ServerCommand"),
    ...typeLiterals(server, "packages/contracts/src/project.ts", "ProjectMutation"),
    ...typeLiterals(server, "apps/server/src/orchestration-v2/ProjectCommands.ts", "ProjectCommand"),
  ];
  return [...new Set(types)].map((name) => {
    const refs = serverLiterals(name);
    const contract = refs.filter(
      (ref) => rel(ref.file).startsWith("packages/contracts/") && /Schema\.Literals?\b/.test(literalCall(ref.node)),
    );
    const declared = contract.length > 0 ? contract : refs.filter((ref) => ts.isLiteralTypeNode(ref.node.parent));
    const handled = refs
      .filter((ref) => rel(ref.file).startsWith(SERVER) && isTest(ref.node) && !isRouting(ref.node))
      // The planner's own cases say most about a command.
      .sort((a, b) => rank(rel(a.file)) - rank(rel(b.file)));
    const seeds = webLiterals(name).filter((ref) => isTypeProperty(ref.node));
    return {
      kind: "command",
      name,
      defined: first(server, declared, 1),
      handled: first(server, handled, 3),
      usedBy: usedBy(web, seeds),
    };
  });
}

function rank(file) {
  if (file.endsWith("orchestration-v2/Orchestrator.ts")) return 0;
  if (file.endsWith("orchestration-v2/ProjectCommands.ts")) return 0;
  return file.startsWith(`${SERVER}orchestration-v2/`) ? 1 : 2;
}

function literalCall(node) {
  let current = node.parent;
  if (ts.isArrayLiteralExpression(current)) current = current.parent;
  return ts.isCallExpression(current) ? current.expression.getText() : "";
}

export function eventRows({ server, web, serverLiterals, webLiterals }) {
  const domain = typeLiterals(server, "packages/contracts/src/orchestrationV2.ts", "OrchestrationV2DomainEvent");
  const project = typeLiterals(server, "packages/contracts/src/applicationEvent.ts", "ApplicationProjectEvent");
  return [...domain, ...project].map((name) => {
    const refs = serverLiterals(name);
    const inServer = refs.filter((ref) => rel(ref.file).startsWith(SERVER) && !rel(ref.file).includes("/Migrations/"));
    const emitted = inServer.filter((ref) => isTypeProperty(ref.node) || isReturned(ref.node));
    const projected = inServer
      .filter((ref) => isTest(ref.node))
      .sort((a, b) => projectorRank(rel(a.file)) - projectorRank(rel(b.file)));
    const handled = [
      ...first(server, emitted, 2).map((at) => `emit ${at}`),
      ...first(server, projected, 2).map((at) => `read ${at}`),
    ];
    const contract = refs.filter(
      (ref) => rel(ref.file).startsWith("packages/contracts/") && /Schema\.Literals?\b/.test(literalCall(ref.node)),
    );
    return {
      kind: "event",
      name,
      defined: first(server, contract, 1),
      handled,
      usedBy: usedBy(web, webLiterals(name).filter((ref) => isTest(ref.node))),
    };
  });
}

function projectorRank(file) {
  return /Project(ion)?Store\.ts$/.test(file) ? 0 : 1;
}

export function literalIndexes({ server, web }) {
  return {
    serverLiterals: literalIndex(server, "apps/server/src/", "packages/contracts/src/"),
    webLiterals: literalIndex(web, "apps/web/src/", "packages/client-runtime/src/"),
  };
}

// Shared helpers of the list: constant values, literal searches and "which
// screens use this".
import { enclosingHandle, rel, ts } from "./program.mjs";

const WEB = "apps/web/src/";
const CLIENT = "packages/client-runtime/src/";
// The socket plumbing calls every method; following it would name every screen.
const PLUMBING = ["packages/client-runtime/src/rpc/"];

/**
 * Follows `seeds` (references `{file, pos, node}` found in `web`) through
 * client modules to the screens that use them.
 */
export function usedBy(web, seeds, { depth = 3 } = {}) {
  const screens = new Set();
  const modules = new Set();
  const seen = new Set();
  const queue = seeds.map((ref) => ({ ...ref, depth: 0 }));
  for (const ref of queue) {
    const file = rel(ref.file);
    const isScreen = file.startsWith(WEB) && !file.startsWith(`${WEB}state/`);
    if (isScreen) {
      screens.add(file.slice(WEB.length));
      continue;
    }
    if (file.startsWith(CLIENT)) modules.add(`client:${file.slice(CLIENT.length)}`);
    else if (file.startsWith(WEB)) modules.add(file.slice(WEB.length));
    else continue;
    if (ref.depth >= depth || PLUMBING.some((prefix) => file.startsWith(prefix))) continue;
    const handle = enclosingHandle(ref.node);
    if (!handle) continue;
    const key = `${ref.file}:${handle.getStart()}`;
    if (seen.has(key)) continue;
    seen.add(key);
    for (const next of web.references(ref.file, handle.getStart())) {
      if (next.file === ref.file && next.pos === handle.getStart()) continue;
      queue.push({ ...next, depth: ref.depth + 1 });
    }
  }
  return screens.size > 0 ? [...screens].sort() : [...modules].sort();
}

/** The string a constant expression always has, or `undefined`. */
export function constantString(checker, node, seen = new Set()) {
  if (!node || seen.has(node)) return undefined;
  seen.add(node);
  if (ts.isStringLiteralLike(node)) return node.text;
  if (ts.isAsExpression(node) || ts.isParenthesizedExpression(node) || ts.isSatisfiesExpression(node)) {
    return constantString(checker, node.expression, seen);
  }
  if (ts.isTemplateExpression(node)) {
    let text = node.head.text;
    for (const span of node.templateSpans) {
      const value = constantString(checker, span.expression, new Set(seen));
      if (value === undefined) return undefined;
      text += value + span.literal.text;
    }
    return text;
  }
  if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken) {
    const left = constantString(checker, node.left, new Set(seen));
    const right = constantString(checker, node.right, new Set(seen));
    return left === undefined || right === undefined ? undefined : left + right;
  }
  if (ts.isIdentifier(node) || ts.isPropertyAccessExpression(node)) {
    let symbol = checker.getSymbolAtLocation(ts.isIdentifier(node) ? node : node.name);
    if (!symbol) return undefined;
    if (symbol.flags & ts.SymbolFlags.Alias) symbol = checker.getAliasedSymbol(symbol);
    const declaration = symbol.valueDeclaration;
    if (declaration && (ts.isVariableDeclaration(declaration) || ts.isPropertyAssignment(declaration))) {
      return constantString(checker, declaration.initializer, seen);
    }
  }
  return undefined;
}

/**
 * Every string literal under the given prefixes, by its text. Built once per
 * program, since most kinds of row look for literals.
 */
export function literalIndex(index, ...prefixes) {
  const literals = new Map();
  for (const prefix of prefixes) {
    index.forEachNode(prefix, (node, file) => {
      if (!ts.isStringLiteralLike(node)) return;
      const ref = { file: file.fileName, pos: node.getStart(file), node };
      const list = literals.get(node.text);
      if (list) list.push(ref);
      else literals.set(node.text, [ref]);
    });
  }
  return (text) => literals.get(text) ?? [];
}

/** `type: "x"`, also through `type: flag ? "x" : "y"`. */
export function isTypeProperty(node) {
  let current = node.parent;
  if (current && ts.isConditionalExpression(current)) current = current.parent;
  return Boolean(current && ts.isPropertyAssignment(current) && current.name.getText() === "type");
}

/** `return "x"`, also through `as const`: how a type chosen by a switch is emitted. */
export function isReturned(node) {
  let current = node.parent;
  if (current && ts.isAsExpression(current)) current = current.parent;
  return Boolean(current && ts.isReturnStatement(current));
}

/** `case "x":` or a comparison with `"x"`. */
export function isTest(node) {
  const parent = node.parent;
  if (ts.isCaseClause(parent)) return true;
  if (!ts.isBinaryExpression(parent)) return false;
  const operator = parent.operatorToken.kind;
  return operator === ts.SyntaxKind.EqualsEqualsEqualsToken || operator === ts.SyntaxKind.ExclamationEqualsEqualsToken;
}

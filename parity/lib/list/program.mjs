// A TypeScript language service over part of the upstream checkout, used to
// find where a name is declared and who refers to it.
import * as fs from "node:fs";
import * as path from "node:path";
import { createRequire } from "node:module";

import { UPSTREAM } from "../upstream.mjs";

// No upstream package depends on `typescript` itself; it is in pnpm's store
// because their tools do.
function loadTypeScript() {
  const store = path.join(UPSTREAM, "node_modules", ".pnpm");
  const version = (name) => name.slice("typescript@".length).split("_")[0];
  const found = fs
    .readdirSync(store)
    .filter((name) => name.startsWith("typescript@"))
    .filter((name) => fs.existsSync(path.join(store, name, "node_modules/typescript/lib/typescript.js")))
    .sort((a, b) => version(b).localeCompare(version(a), undefined, { numeric: true }));
  if (found.length === 0) throw new Error(`no typescript in ${store}`);
  return createRequire(import.meta.url)(path.join(store, found[0], "node_modules/typescript"));
}

export const ts = loadTypeScript();

export const rel = (file) => path.relative(UPSTREAM, file).split(path.sep).join("/");

const isTest = (name) =>
  /\.(test|testkit|browser\.test)\.tsx?$/.test(name) || /(^|\/)(testkit|testUtils|__tests__)\//.test(name);

/** Every non-test TypeScript file under the given upstream directories. */
export function sourceFiles(...dirs) {
  const out = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const file = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        if (entry.name !== "node_modules") walk(file);
      } else if (/\.tsx?$/.test(entry.name) && !isTest(rel(file))) {
        out.push(file);
      }
    }
  };
  for (const dir of dirs) walk(path.join(UPSTREAM, dir));
  return out.sort();
}

export function openProgram({ dirs, tsconfig }) {
  const roots = sourceFiles(...dirs);
  const config = ts.getParsedCommandLineOfConfigFile(
    path.join(UPSTREAM, tsconfig),
    {},
    { ...ts.sys, onUnRecoverableConfigFileDiagnostic: (d) => console.error(d.messageText) },
  );
  const options = { ...config.options, noEmit: true };
  const snapshots = new Map();
  const host = {
    getScriptFileNames: () => roots,
    getScriptVersion: () => "1",
    getScriptSnapshot: (file) => {
      if (!snapshots.has(file)) {
        const text = ts.sys.readFile(file);
        snapshots.set(file, text === undefined ? undefined : ts.ScriptSnapshot.fromString(text));
      }
      return snapshots.get(file);
    },
    getCurrentDirectory: () => path.join(UPSTREAM, path.dirname(tsconfig)),
    getCompilationSettings: () => options,
    getDefaultLibFileName: (o) => ts.getDefaultLibFilePath(o),
    fileExists: ts.sys.fileExists,
    readFile: ts.sys.readFile,
    readDirectory: ts.sys.readDirectory,
    directoryExists: ts.sys.directoryExists,
    getDirectories: ts.sys.getDirectories,
    realpath: ts.sys.realpath,
  };
  const service = ts.createLanguageService(host);
  const program = service.getProgram();
  const checker = program.getTypeChecker();

  const sourceFile = (file) => {
    const found = program.getSourceFile(path.isAbsolute(file) ? file : path.join(UPSTREAM, file));
    if (!found) throw new Error(`not in the program: ${file}`);
    return found;
  };
  const lineOf = (file, pos) => sourceFile(file).getLineAndCharacterOfPosition(pos).line + 1;
  const at = (node) => `${rel(node.getSourceFile().fileName)}:${lineOf(node.getSourceFile().fileName, node.getStart())}`;

  /** Calls `visit` on every node of the program's own non-test files under `prefix`. */
  const forEachNode = (prefix, visit) => {
    for (const file of program.getSourceFiles()) {
      const name = rel(file.fileName);
      if (!name.startsWith(prefix) || isTest(name) || file.isDeclarationFile) continue;
      const walk = (node) => {
        visit(node, file);
        ts.forEachChild(node, walk);
      };
      walk(file);
    }
  };

  /** References to the name at `pos`, without tests, as `{file, pos, node}`. */
  const memo = new Map();
  const references = (file, pos) => {
    const key = `${file}:${pos}`;
    if (!memo.has(key)) memo.set(key, findReferences(file, pos));
    return memo.get(key);
  };
  const findReferences = (file, pos) =>
    (service.findReferences(file, pos) ?? [])
      .flatMap((entry) => entry.references)
      .filter((ref) => !isTest(rel(ref.fileName)) && !ref.fileName.includes("/node_modules/"))
      .map((ref) => ({
        file: ref.fileName,
        pos: ref.textSpan.start,
        node: nodeAt(sourceFile(ref.fileName), ref.textSpan.start),
      }));

  /** The initializer-bearing declaration `name` at the top level of a file. */
  const declaration = (file, name) => {
    let found;
    sourceFile(file).forEachChild((node) => {
      if (ts.isVariableStatement(node)) {
        for (const d of node.declarationList.declarations) {
          if (d.name.getText() === name) found = d;
        }
      } else if (node.name?.text === name) {
        found = node;
      }
    });
    if (!found) throw new Error(`${file} declares no ${name}`);
    return found;
  };

  return { program, checker, service, sourceFile, lineOf, at, forEachNode, references, declaration };
}

export function nodeAt(sourceFile, pos) {
  let node = sourceFile;
  for (;;) {
    const child = node.getChildren(sourceFile).find((c) => c.getStart(sourceFile) <= pos && pos < c.getEnd());
    if (!child) return node;
    node = child;
  }
}

// Properties that describe a value and are not how callers reach it.
const PLAIN_PROPERTIES = new Set(["type", "tag", "label", "kind", "method"]);

/**
 * The name other code would use to reach the reference at `node`: the property
 * of a returned or exported object, else the top-level declaration around it.
 */
export function enclosingHandle(node) {
  for (let current = node; current.parent; current = current.parent) {
    const parent = current.parent;
    const isMember =
      (ts.isPropertyAssignment(current) || ts.isShorthandPropertyAssignment(current) || ts.isMethodDeclaration(current)) &&
      ts.isObjectLiteralExpression(parent) &&
      !PLAIN_PROPERTIES.has(current.name.getText()) &&
      isExposedObject(parent);
    if (isMember) return current.name;
    if (ts.isSourceFile(parent)) {
      if (ts.isVariableStatement(current)) return current.declarationList.declarations[0].name;
      return current.name ?? null;
    }
  }
  return null;
}

// An object literal whose members callers name: returned by a function, the
// value of a top-level constant, or a member of such an object.
function isExposedObject(object) {
  let current = object;
  while (current.parent) {
    const parent = current.parent;
    if (ts.isReturnStatement(parent) || (ts.isArrowFunction(parent) && parent.body === current)) return true;
    if (ts.isVariableDeclaration(parent)) return ts.isSourceFile(parent.parent.parent.parent);
    if (ts.isParenthesizedExpression(parent) || ts.isAsExpression(parent) || ts.isSatisfiesExpression(parent)) {
      current = parent;
    } else if (ts.isPropertyAssignment(parent) && ts.isObjectLiteralExpression(parent.parent)) {
      current = parent.parent;
    } else {
      return false;
    }
  }
  return false;
}

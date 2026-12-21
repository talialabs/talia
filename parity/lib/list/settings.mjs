// One row per settings key the server reads. A key nothing on the server reads
// is stored and returned only, which the `server.updateSettings` row covers.
import * as fs from "node:fs";
import * as path from "node:path";

import { UPSTREAM } from "../upstream.mjs";
import { rel, ts } from "./program.mjs";
import { usedBy } from "./refs.mjs";

const CONTRACT = "packages/contracts/src/settings.ts";

// Keys whose value is a map or list of a struct with settings of its own.
const ENTRIES = {
  projectSettingsOverrides: "*",
  providerInstances: "*",
  sourceControlHosts: "*",
  textGenerators: "*",
  secretProviders: "*",
  usageLimitSources: "*",
  mcpServers: "*",
  codexMcpToolApprovals: "*",
};

// The settings of one provider instance's `config`, by driver.
const DRIVERS = [
  ["codex", "packages/contracts/src/settings.ts", "CodexSettings"],
  ["claudeAgent", "packages/contracts/src/settings.ts", "ClaudeSettings"],
  ["antigravity", "packages/contracts/src/settings.ts", "AntigravitySettings"],
  ["acpRegistry", "packages/provider-acp-registry/src/settings.ts", "AcpRegistrySettings"],
  ["cursor", "packages/provider-cursor/src/settings.ts", "CursorSettings"],
  ["fx", "packages/provider-fx/src/settings.ts", "FxSettings"],
  ["kiro", "packages/provider-kiro/src/settings.ts", "KiroSettings"],
  ["muse", "packages/provider-muse/src/settings.ts", "MuseSettings"],
  ["opencode", "packages/provider-opencode/src/settings.ts", "OpenCodeSettings"],
  ["pi", "packages/provider-pi/src/settings.ts", "PiSettings"],
];

// The settings of one source control kind, under `sourceControlHosts`.
const HOSTS = ["bitbucket", "gitcafe", "github", "tanstack-source"];

export function settingRows({ server, web }) {
  checkDrivers();
  const { checker } = server;
  const rows = [];
  const storedOnly = [];

  const typeOfAlias = (file, name) => {
    const node = server.declaration(file, name);
    const symbol = checker.getSymbolAtLocation(node.name);
    if (ts.isVariableDeclaration(node)) {
      // `const X = schema`: its decoded type is the `Type` member.
      const schema = checker.getTypeOfSymbolAtLocation(symbol, node);
      return checker.getTypeOfSymbolAtLocation(schema.getProperty("Type"), node);
    }
    return checker.getDeclaredTypeOfSymbol(symbol);
  };

  // The struct a settings value is, when its fields are declared as settings.
  const fieldsOf = (type, location) => {
    const members = type.isUnion() ? type.types : [type];
    const objects = members.filter((member) => member.flags & (ts.TypeFlags.Object | ts.TypeFlags.Intersection));
    const fields = new Map();
    for (const object of objects) {
      if (checker.isArrayType(object) || checker.isTupleType(object)) continue;
      for (const property of checker.getPropertiesOfType(object)) {
        const declaration = property.declarations?.[0];
        if (!declaration?.name || !rel(declaration.getSourceFile().fileName).startsWith("packages/")) continue;
        if (!/(settings|mcpServers|secretProvider|providerInstance)\w*\.ts$/i.test(declaration.getSourceFile().fileName)) continue;
        fields.set(property.name, property);
      }
    }
    return [...fields.values()];
  };

  const entryType = (type) => {
    const members = type.isUnion() ? type.types : [type];
    for (const member of members) {
      if (checker.isArrayType(member)) return checker.getTypeArguments(member)[0];
      // Also a record with branded keys, which has no plain string index.
      const [index] = checker.getIndexInfosOfType(member);
      if (index) return index.type;
    }
    return undefined;
  };

  const add = (name, property) => {
    const declaration = property.declarations[0];
    const file = declaration.getSourceFile().fileName;
    const position = declaration.name.getStart();
    const readers = server
      .references(file, position)
      .filter((ref) => !(ref.file === file && ref.pos === position))
      .filter((ref) => /^(apps\/server\/src|packages\/(?!contracts\/|client-runtime\/)[\w-]+\/src)\//.test(rel(ref.file)))
      // Declaring files, which name a key without acting on it.
      .filter((ref) => !/\/(client|shared\/definition|settings)\.ts$/.test(rel(ref.file)));
    if (readers.length === 0) {
      storedOnly.push(name);
      return false;
    }
    const inWeb = web.program.getSourceFile(file)
      ? web.references(file, position).filter((ref) => !rel(ref.file).startsWith("packages/contracts/"))
      : [];
    const places = [...new Set(readers.map((ref) => server.at(ref.node)))];
    rows.push({
      kind: "setting",
      name,
      defined: [server.at(declaration)],
      handled: places.length > 3 ? [...places.slice(0, 3), `+${places.length - 3} more`] : places,
      usedBy: usedBy(web, inWeb, { depth: 0 }),
    });
    return true;
  };

  const visit = (prefix, type, location, depth) => {
    for (const property of fieldsOf(type, location)) {
      const name = `${prefix}${property.name}`;
      const value = checker.getTypeOfSymbolAtLocation(property, location);
      add(name, property);
      if (depth >= 2) continue;
      if (ENTRIES[name]) {
        const entry = entryType(value);
        if (entry) visit(`${name}.*.`, entry, location, depth + 1);
      } else {
        visit(`${name}.`, value, location, depth + 1);
      }
    }
  };

  const root = server.declaration(CONTRACT, "ServerSettings");
  visit("", typeOfAlias(CONTRACT, "ServerSettings"), root, 0);
  for (const [driver, file, name] of DRIVERS) {
    const location = server.declaration(file, name);
    for (const property of checker.getPropertiesOfType(typeOfAlias(file, name))) {
      if (property.declarations?.[0]?.name) add(`providerInstances.*.config[${driver}].${property.name}`, property);
    }
  }
  for (const kind of HOSTS) {
    const file = `packages/source-control-${kind}/src/shared/definition.ts`;
    const location = server.declaration(file, "settings");
    for (const property of checker.getPropertiesOfType(typeOfAlias(file, "settings"))) {
      if (property.declarations?.[0]?.name) add(`sourceControlHosts.*[${kind}].${property.name}`, property);
    }
  }
  return { rows, storedOnly };
}

// A driver added upstream must get a line in `DRIVERS` or `HOSTS`.
function checkDrivers() {
  for (const dir of fs.readdirSync(path.join(UPSTREAM, "packages"))) {
    const file = path.join(UPSTREAM, "packages", dir, "src", "shared", "definition.ts");
    const kind = dir.replace("source-control-", "");
    if (kind === dir || kind === "core" || !fs.existsSync(file) || HOSTS.includes(kind)) continue;
    if (fs.readFileSync(file, "utf8").includes("export const settings = makeProviderSettingsSchema")) {
      throw new Error(`settings.mjs: add ${kind} to HOSTS`);
    }
  }
  const known = new Set(DRIVERS.map(([, , name]) => name));
  for (const dir of fs.readdirSync(path.join(UPSTREAM, "packages"))) {
    const file = path.join(UPSTREAM, "packages", dir, "src", "settings.ts");
    if (!dir.startsWith("provider-") || !fs.existsSync(file)) continue;
    for (const [, name] of fs.readFileSync(file, "utf8").matchAll(/export const (\w+) = makeProviderSettingsSchema/g)) {
      if (!known.has(name)) throw new Error(`settings.mjs: add the driver of ${name} to DRIVERS`);
    }
  }
}

// Loads the pinned upstream checkout: Effect, the contracts, the RPC group, the
// HTTP API and the MCP toolkits, and lists every schema talia needs with the
// codec upstream applies to it.
//
// Nothing is written to the checkout.
import * as fs from "node:fs";
import { createRequire, registerHooks } from "node:module";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

/** Every schema talia may be asked about. */
export async function loadUpstream(upstreamDir) {
  const upstream = path.resolve(upstreamDir);
  const contractsDir = path.join(upstream, "packages/contracts");
  const serverDir = path.join(upstream, "apps/server");

  // Two changes to upstream's source, made only as this process loads it:
  //
  // - `McpHttpServer` does not export the function that builds the schema a tool
  //   call is decoded with, so export it.
  // - The `ForwardCompatible*` helpers keep their inner schema to themselves,
  //   inside a decoder; pin it to the decoder.
  registerHooks({
    load(url, context, nextLoad) {
      const result = nextLoad(url, context);
      const mcp = url.endsWith("/apps/server/src/mcp/McpHttpServer.ts");
      if (!mcp && !url.endsWith("/packages/contracts/src/baseSchemas.ts")) return result;
      let source = Buffer.from(result.source).toString("utf8");
      if (mcp) {
        source += "\nexport { decodeAsAdvertised as __decodeAsAdvertised };\n";
      } else {
        const decoder = "Schema.decodeUnknownOption(value as never);";
        const parts = source.split(decoder);
        if (parts.length !== 4) throw new Error(`schema-ast: baseSchemas.ts has ${parts.length - 1} inner decoders, not 3`);
        source = parts.join("Object.assign(Schema.decodeUnknownOption(value as never), { __taliaSchema: value });");
      }
      return { ...result, source };
    },
  });

  const contractsRequire = createRequire(path.join(contractsDir, "package.json"));
  const effectRoot = path.dirname(contractsRequire.resolve("effect/package.json"));
  const effect = (file) => import(pathToFileURL(path.join(effectRoot, "dist", file)).href);
  const Schema = await effect("Schema.js");
  const SchemaAST = await effect("SchemaAST.js");
  const SchemaIssue = await effect("SchemaIssue.js");
  const Effect = await effect("Effect.js");
  const Exit = await effect("Exit.js");
  const Cause = await effect("Cause.js");
  const Option = await effect("Option.js");
  const DateTime = await effect("DateTime.js");
  const Duration = await effect("Duration.js");
  const Redacted = await effect("Redacted.js");
  const SchemaParser = await effect("SchemaParser.js");
  const RpcSchema = await effect("rpc/RpcSchema.js");
  const HttpApi = await effect("http-api/HttpApi.js");
  const Tool = await effect("ai/Tool.js");
  const Context = await effect("Context.js");
  const ToCodec = await effect("internal/schema/toCodec.js");
  const annotations = await effect("internal/schema/annotations.js");
  const codec = ToCodec.toCodecJsonAST;

  const importFrom = (dir, file) => import(pathToFileURL(path.join(dir, file)).href);

  const roots = new Map();
  const add = (name, ast, options) => {
    if (roots.has(name)) throw new Error(`schema-ast: two schemas are called ${name}`);
    roots.set(name, { name, ast, options });
  };

  // Every schema a contracts module exports, by its export name.
  const srcDir = path.join(contractsDir, "src");
  const exported = new Map();
  const contracts = {};
  const files = fs
    .readdirSync(srcDir)
    .filter((file) => file.endsWith(".ts") && !file.endsWith(".test.ts") && file !== "index.ts")
    .sort();
  for (const file of files) {
    const module = await importFrom(srcDir, file);
    Object.assign(contracts, module);
    for (const [name, value] of Object.entries(module)) {
      if (!Schema.isSchema(value)) continue;
      const previous = exported.get(name);
      if (previous !== undefined && previous !== value) {
        throw new Error(`schema-ast: ${name} is exported twice with different schemas`);
      }
      exported.set(name, value);
    }
  }
  for (const name of [...exported.keys()].sort()) add(name, codec(exported.get(name).ast));

  // What the WebSocket RPC server decodes and encodes, method by method.
  const { WsRpcGroup } = await importFrom(srcDir, "rpc.ts");
  for (const [tag, rpc] of WsRpcGroup.requests) {
    const stream = RpcSchema.getStreamSchemas(rpc.successSchema);
    const failures = new Set([rpc.errorSchema]);
    if (Option.isSome(stream)) failures.add(stream.value.error);
    for (const middleware of rpc.middlewares) failures.add(middleware.error);
    add(`rpc:${tag}:payload`, codec(rpc.payloadSchema.ast));
    add(`rpc:${tag}:success`, codec((Option.isSome(stream) ? stream.value.success : rpc.successSchema).ast));
    add(`rpc:${tag}:error`, codec(Schema.Union([...failures]).ast));
  }

  // The HTTP API's request parts, with the codecs `HttpApiBuilder` uses.
  const { EnvironmentHttpApi } = await importFrom(srcDir, "environmentHttp.ts");
  for (const [groupName, group] of Object.entries(EnvironmentHttpApi.groups)) {
    for (const [endpointName, endpoint] of Object.entries(group.endpoints)) {
      const base = `http:${groupName}.${endpointName}`;
      const merged = HttpApi.getSlotParseOptions(
        Context.merge(Context.merge(EnvironmentHttpApi.annotations, group.annotations), endpoint.annotations),
      );
      for (const [part, options] of [["params", merged.params], ["headers", merged.headers]]) {
        if (endpoint[part] !== undefined) add(`${base}:${part}`, endpoint[part].ast, options);
      }
      if (endpoint.query !== undefined) {
        add(`${base}:query`, Schema.toCodecArrayFromSingle(endpoint.query).ast, merged.query);
      }
      for (const [contentType, { encoding, schemas }] of endpoint.payload) {
        if (encoding._tag === "Stream" || encoding._tag === "Multipart") continue;
        const schema = Schema.Union(schemas);
        const decoded = encoding._tag === "FormUrlEncoded" ? Schema.toCodecArrayFromSingle(schema) : schema;
        add(`${base}:payload:${contentType}`, decoded.ast, merged.payload);
      }
    }
  }

  // MCP tool parameters, composed as `McpHttpServer` and `Toolkit` compose them.
  const { __decodeAsAdvertised } = await importFrom(serverDir, "src/mcp/McpHttpServer.ts");
  const toolkitsDir = path.join(serverDir, "src/mcp/toolkits");
  // These three are served by hand-written handlers that call `handle` without
  // parse options.
  const defaultOptionTools = new Set(["preview_snapshot", "device_screenshot", "html_preview"]);
  const tools = new Map();
  for (const entry of fs.readdirSync(toolkitsDir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    if (!entry.isDirectory()) continue;
    const module = await importFrom(toolkitsDir, `${entry.name}/tools.ts`);
    for (const value of Object.values(module)) {
      if (typeof value?.tools !== "object" || value.tools === null) continue;
      for (const [name, tool] of Object.entries(__decodeAsAdvertised(value).tools)) {
        const original = value.tools[name];
        const seen = tools.get(name);
        if (seen !== undefined && seen.original !== original) throw new Error(`schema-ast: two tools are called ${name}`);
        tools.set(name, { original, tool });
      }
    }
  }
  for (const name of [...tools.keys()].sort()) {
    const { original, tool } = tools.get(name);
    if (!Schema.isSchema(tool.parametersSchema)) continue;
    const options = defaultOptionTools.has(name)
      ? undefined
      : { errors: "all", onExcessProperty: Tool.getStrictMode(original) === true ? "error" : "ignore" };
    add(`mcp:${name}:parameters`, codec(tool.parametersSchema.ast), options);
  }

  return {
    roots: [...roots.values()],
    effectRoot,
    effectVersion: JSON.parse(fs.readFileSync(path.join(effectRoot, "package.json"), "utf8")).version,
    Schema,
    SchemaAST,
    SchemaIssue,
    SchemaParser,
    Effect,
    Exit,
    Cause,
    Option,
    DateTime,
    Duration,
    Redacted,
    getExpected: annotations.getExpected,
    contracts,
    upstream,
  };
}

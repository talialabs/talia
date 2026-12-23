// Records what upstream makes of the environments, settings and documents in
// export.json, into expected/export.json: where each signal is exported
// (`shared/otelEnvironment.ts`), effect's `http/protobuf` bytes, and what the
// trace file records of the web app's spans (`shared/observability.ts`).
//
//   . scripts/upstream-env.sh
//   env -u XDG_RUNTIME_DIR node crates/talia-host/tests/upstream/make-export.mjs
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");
const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const require = NodeModule.createRequire(NodePath.join(upstream, "apps/server/package.json"));
const load = (path) => import(NodeURL.pathToFileURL(path).href);
const dependency = (name) => load(require.resolve(name));

const Effect = await dependency("effect/Effect");
const Option = await dependency("effect/Option");
const Schema = await dependency("effect/Schema");
const ConfigProvider = await dependency("effect/ConfigProvider");
const Protobuf = await load(
  NodePath.join(
    NodePath.dirname(require.resolve("effect/observability/OtlpExporter")),
    "internal/otlpProtobuf.js",
  ),
);
const shared = (name) => load(NodePath.join(upstream, "packages/shared/src", `${name}.ts`));
const Otel = await shared("otelEnvironment");
const Observability = await shared("observability");

const made = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "export.json"), "utf8"));

async function environment({ env, saved }) {
  const otel = await Effect.runPromise(
    Otel.load.pipe(Effect.provide(ConfigProvider.layer(ConfigProvider.fromEnv({ env })))),
  );
  // As `cli/config.ts` puts its own variables together.
  const t3 = {
    protocol: env.T3CODE_OTLP_PROTOCOL ?? "http/json",
    headers: env.T3CODE_OTLP_HEADERS
      ? Schema.decodeUnknownSync(Observability.OtlpHeadersFromString)(env.T3CODE_OTLP_HEADERS)
      : undefined,
    exportIntervalMs: Number(env.T3CODE_OTLP_EXPORT_INTERVAL_MS ?? 10_000),
  };
  const signals = {};
  for (const signal of ["traces", "metrics", "logs"]) {
    const name = signal[0].toUpperCase() + signal.slice(1);
    const found = Otel.resolveSignalEndpoint(
      otel,
      signal,
      { url: env[`T3CODE_OTLP_${signal.toUpperCase()}_URL`], export: t3 },
      { bootstrapUrl: undefined, settingsUrl: saved[`otlp${name}Url`]?.trim() },
    );
    signals[signal] = found
      ? {
          url: found.url,
          protocol: found.export.protocol,
          headers: found.export.headers ?? {},
          exportIntervalMs: found.export.exportIntervalMs,
          source: found.source,
          variable: found.variable ?? null,
        }
      : null;
  }
  return { signals, warnings: otel.warnings, attributes: otel.resourceAttributes };
}

// Whether upstream starts with one of its own settings, and what it reads. The
// three definitions are those of `EnvServerConfig` in `cli/config.ts`, which
// does not export it.
const Config = await dependency("effect/Config");
const own = {
  T3CODE_OTLP_PROTOCOL: Config.schema(Observability.OtlpProtocol, "T3CODE_OTLP_PROTOCOL").pipe(
    Config.withDefault("http/json"),
  ),
  T3CODE_OTLP_HEADERS: Config.schema(
    Observability.OtlpHeadersFromString,
    "T3CODE_OTLP_HEADERS",
  ).pipe(Config.option, Config.map(Option.getOrUndefined)),
  T3CODE_OTLP_EXPORT_INTERVAL_MS: Config.Int("T3CODE_OTLP_EXPORT_INTERVAL_MS").pipe(
    Config.withDefault(10_000),
  ),
};
async function setting([name, value]) {
  const provider = ConfigProvider.fromEnv({ env: { [name]: value } });
  const exit = await Effect.runPromise(
    Effect.exit(own[name].pipe(Effect.provide(ConfigProvider.layer(provider)))),
  );
  return exit._tag === "Success" ? { read: exit.value ?? null } : { refused: true };
}

const environments = {};
for (const one of made.environments) environments[one.name] = await environment(one);

const encoders = {
  traces: Protobuf.encodeTracesData,
  logs: Protobuf.encodeLogsData,
  metrics: Protobuf.encodeMetricsData,
};
const protobuf = {};
for (const [name, data] of Object.entries(made.protobuf)) {
  protobuf[name] = Buffer.from(encoders[name.split(" ")[0]](data)).toString("hex");
}

// `null` where upstream cannot read the batch: it records nothing of it.
const browser = made.browser.map(({ name, batch }) => {
  try {
    const records = Observability.decodeOtlpTraceRecords(batch).filter(
      (record) => !Observability.isDroppableRoutineOtlpRecord(record),
    );
    return { name, records: JSON.parse(JSON.stringify(records)) };
  } catch {
    return { name, records: null };
  }
});

const settings = [];
for (const one of made.settings) settings.push(await setting(one));

NodeFS.writeFileSync(
  NodePath.join(here, "expected/export.json"),
  `${JSON.stringify({ environments, settings, protobuf, browser }, null, 1)}\n`,
);

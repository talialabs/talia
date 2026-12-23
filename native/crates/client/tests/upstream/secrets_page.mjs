// Writes expected/secrets_page.json: what the redesigned web app's own code makes of the secret
// providers of Settings, Secrets: how a saved one is read, what a draft of the dialog is saved as or
// refused for, and what reads from a provider. Made-up providers and settings; the references name
// nothing. Needs `. scripts/upstream-env.sh`, then `node secrets_page.mjs`.
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;

const scratch = mkdtempSync(join(tmpdir(), "talia-secrets-page-"));
try {
  const archive = join(scratch, "web.tar");
  execFileSync("git", ["-C", upstream, "archive", `--output=${archive}`, WEB, "apps/web/src", "packages"]);
  execFileSync("tar", ["-xf", archive, "-C", scratch]);
  symlinkSync(join(upstream, "apps/web/node_modules"), join(scratch, "node_modules"));

  const store = join(upstream, "node_modules/.pnpm");
  const newest = (name) =>
    readdirSync(store)
      .filter((found) => found.startsWith(`${name}@`))
      .sort()
      .at(-1);
  const esbuild = await import(join(store, newest("esbuild"), "node_modules/esbuild/lib/main.js"));

  /** The words as they are written: translating them is not this app's to do. */
  const GT = `
export const msg = (first, ...rest) => {
  if (typeof first === "string") return first;
  if (Array.isArray(first)) return String.raw({ raw: first }, ...rest.map((value) => String(value && typeof value === "object" ? Object.values(value)[0] : value)));
  return (strings, ...values) => String.raw({ raw: strings }, ...values.map((value) => String(Object.values(value)[0])));
};
export const mSource = (message) => message;
export const isMsg = (value) => typeof value === "string";
export const getMessages = async () => mSource;
export const useMessages = () => mSource;
export const useGT = () => mSource;
export const plural = () => "";
export const derive = (value) => value;
export const T = () => null;
export const Var = () => null;
export const Plural = () => null;
export const part = () => "";
export const select = () => "";
export const useLocale = () => "en";
export const getLocale = () => "en";
export const setLocale = () => {};
export const decodeMsg = (value) => value;
export const useDefaultLocale = () => "en";
export const t = mSource;
`;

  const file = (path) =>
    [path, `${path}.ts`, `${path}.tsx`, join(path, "index.ts")].find(
      (found) => existsSync(found) && statSync(found).isFile(),
    );
  const sources = {
    name: "sources",
    setup(build) {
      build.onResolve({ filter: /\?(url|raw|worker.*|inline)$/ }, (args) => ({
        path: args.path,
        namespace: "file-stub",
      }));
      build.onLoad({ filter: /.*/, namespace: "file-stub" }, () => ({
        contents: 'export default "";',
        loader: "js",
      }));
      // A package the checkout's older web app does not install; nothing asked for here runs it.
      build.onResolve({ filter: /^@pierre\/words/ }, (args) => ({ path: args.path, namespace: "none" }));
      build.onLoad({ filter: /.*/, namespace: "none" }, () => ({ contents: "module.exports = {};", loader: "js" }));
      build.onResolve({ filter: /^gt-(react|i18n)$/ }, () => ({ path: "gt", namespace: "stub" }));
      build.onLoad({ filter: /.*/, namespace: "stub" }, () => ({ contents: GT, loader: "js" }));
      build.onResolve({ filter: /^~\/(branding|env)$/ }, (args) => ({
        path: args.path,
        namespace: "flags",
      }));
      build.onLoad({ filter: /.*/, namespace: "flags" }, () => ({
        contents: "export const HOSTED_APP_CHANNEL = null; export const isElectron = true;",
        loader: "js",
      }));
      build.onResolve({ filter: /^~\// }, (args) => ({
        path: file(join(scratch, "apps/web/src", args.path.slice(2))),
      }));
      build.onResolve({ filter: /^@t3tools\// }, (args) => {
        const [, name, ...rest] = args.path.split("/");
        const root = join(scratch, "packages", name);
        const exported = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).exports;
        const key = rest.length ? `./${rest.join("/")}` : ".";
        let target = exported[key];
        if (target === undefined) {
          const [pattern, to] = Object.entries(exported).find(
            ([one]) => one.includes("*") && key.startsWith(one.split("*")[0]),
          );
          const held = key.slice(pattern.split("*")[0].length);
          target = JSON.parse(JSON.stringify(to).replaceAll("*", held));
        }
        while (typeof target !== "string") target = target.import ?? target.default ?? target.types;
        return { path: join(root, target) };
      });
    },
  };

  const entry = join(scratch, "apps/web/src/components/settings/secretsEntry.ts");
  writeFileSync(
    entry,
    [
      'export { secretProviderUses } from "./SecretsSettings.logic";',
      'export { classifySecretProvider, draftFromSecretProvider, secretProviderFromDraft } from "./SecretProviderDialog.logic";',
      'export { ServerSettings } from "@t3tools/contracts";',
      'export * as Schema from "effect/Schema";',
      'export * as Result from "effect/Result";',
    ].join("\n"),
  );
  const bundle = join(scratch, "secrets.mjs");
  await esbuild.build({
    entryPoints: [entry],
    outfile: bundle,
    bundle: true,
    platform: "node",
    format: "esm",
    define: { "import.meta.env": "{}" },
    logLevel: "error",
    plugins: [sources],
    nodePaths: [join(upstream, "apps/web/node_modules"), join(store, "node_modules")],
    banner: {
      js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);',
    },
  });
  Object.defineProperty(globalThis, "navigator", {
    value: { platform: "Linux x86_64", userAgent: "node", language: "en", languages: ["en"] },
  });
  const web = await import(bundle);

  // ---- saved providers ----
  const saved = (label, account, kind = "one_password") => ({
    kind,
    label,
    ...(account === undefined ? {} : { config: { account } }),
  });
  const SAVED = [
    saved("Personal", "my.1password.com"),
    saved("Work", "team-1_a.example"),
    saved("Spaced", "two words"),
    saved("Option", "-h"),
    saved("None"),
    saved("Long", "a".repeat(254)),
    saved("Longest", "a".repeat(253)),
    saved("Other", "x", "vault"),
  ];
  const read = SAVED.map((provider) => ({
    provider,
    account: web.classifySecretProvider(provider).account ?? null,
    draft: web.draftFromSecretProvider(provider),
  }));

  // ---- the dialog ----
  const taken = ["personal", "one-password", "one-password-2", "work-vault"];
  const DRAFTS = [
    ["New", "my.1password.com"],
    ["Personal", "my.1password.com"],
    ["  Work Vault  ", " acme "],
    ["Work  Vault!", "acme"],
    ["--A--B--", "acme"],
    ["1Password", "acme"],
    ["Личный", "acme"],
    ["工作", "acme"],
    ["İstanbul Kelvin \u212a", "acme"],
    [`${"a".repeat(63)} b`, "acme"],
    ["\ufeffPadded\u00a0", "\u2003acme\u3000"],
    ["Next\u0085Line", "acme\u0085"],
    ["", ""],
    ["   ", "   "],
    ["", "two words"],
    ["Name", ""],
    ["Name", "-h"],
    ["Name", "me@example.com"],
    ["Name", "https://my.1password.com"],
    ["Personal", "two words"],
    ["Name", "ABC.def_9-"],
    ["a".repeat(64), "a".repeat(253)],
    ["a".repeat(65), "a".repeat(254)],
    ["\u{1f511}".repeat(32), "acme"],
    ["\u{1f511}".repeat(33), "acme"],
  ];
  const drafts = DRAFTS.flatMap(([name, account]) =>
    [null, "personal"].map((editing) => {
      const result = web.secretProviderFromDraft(
        { name, account },
        new Set(taken),
        editing === null ? { mode: "add" } : { mode: "edit", id: editing },
      );
      return {
        name,
        account,
        editing,
        entry: web.Result.isSuccess(result)
          ? {
              id: result.success.id,
              label: result.success.config.label,
              account: result.success.config.config.account,
            }
          : null,
        issues: web.Result.isSuccess(result) ? null : result.failure,
      };
    }),
  );

  // ---- what reads from a provider, from the settings as the server sends them ----
  const ref = (provider, item = "item") => ({ provider, reference: `op://vault/${item}/field` });
  const variable = (name, provider) => ({ name, value: "", sensitive: true, secret: ref(provider) });
  const settings = {
    providerInstances: {
      opencode: {
        driver: "opencode",
        config: { serverPassword: ref("mine"), serverUrl: "http://127.0.0.1:1" },
        environment: [variable("B_KEY", "mine"), { name: "PLAIN", value: "x", sensitive: false }, variable("A_KEY", "mine"), variable("C_KEY", "other")],
      },
      gemini: { driver: "antigravity", displayName: "Gemini work", config: { apiKey: ref("mine") } },
      kimi: { driver: "kiro", environment: [variable("KIRO_API_KEY", "mine")] },
      claude_alt: { driver: "claudeAgent", environment: [variable("ANTHROPIC_API_KEY", "mine")] },
      registry: { driver: "acpRegistry", environment: [variable("TOKEN", "mine")] },
      strange: { driver: "somethingNew", config: { apiKey: ref("mine") }, environment: [variable("TOKEN", "mine")] },
      typed: { driver: "antigravity", config: { apiKey: "\u2022\u2022\u2022\u2022\u2022\u2022" } },
    },
    sourceControlHosts: {
      bitbucket: { apiToken: ref("mine"), email: "someone@example.com", accessToken: ref("mine") },
      "tanstack-source": { tokens: { "source.example.com": ref("mine") } },
      gitcafe: { token: ref("mine") },
      github: { tokens: { "github.com": ref("mine"), "ghe.example.com": ref("other"), "git.example.com": ref("mine") } },
    },
    usageLimitSources: {
      proxy: { kind: "cliproxy", url: "https://proxy.example.com", managementKey: ref("mine") },
      named: { kind: "http", label: "Meter", url: "https://meter.example.com", managementKey: ref("mine") },
      plain: { kind: "http", url: "https://plain.example.com", managementKey: "" },
    },
    textGenerators: {
      local: { kind: "openaiCompatible", baseUrl: "https://models.example.com/v1", apiKey: ref("mine") },
      named: { kind: "anthropic", label: "Writer", baseUrl: "https://api.example.com", apiKey: ref("mine") },
    },
    easDeviceHosts: [{ kind: "eas", id: "eas-1", label: "Cloud phones", accessToken: ref("mine") }],
    simlockDeviceHosts: [
      { kind: "simlock", id: "sim-1", label: "Rack", gatewayUrl: "https://rack.example.com", agentToken: ref("mine") },
    ],
    cloudSpeechCredentials: { elevenlabs: ref("mine"), openai: ref("mine"), xai: ref("other"), openrouter: "" },
  };
  const decoded = web.Schema.decodeUnknownSync(web.ServerSettings)(settings);
  const uses = ["mine", "other", "nobody"].map((id) => ({
    id,
    labels: web.secretProviderUses(decoded, id).map((use) => use.label),
  }));

  const here = new URL(".", import.meta.url).pathname;
  mkdirSync(join(here, "expected"), { recursive: true });
  writeFileSync(
    join(here, "expected/secrets_page.json"),
    `${JSON.stringify({ saved: read, taken, drafts, settings, uses }, null, 1)}\n`,
  );
} finally {
  rmSync(scratch, { recursive: true, force: true });
}

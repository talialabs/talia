// Writes expected/provider_banner.json: what the web app's notice over the message field says of
// made-up providers, run from its own code (`ProviderStatusBanner.tsx`).
// Needs `. scripts/upstream-env.sh`, then `node provider_banner.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const require = createRequire(join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm/esbuild@0.28.2/node_modules/x.js"));
const { transformSync } = require("esbuild");

const pick = (source, names) =>
  names
    .map((name) => {
      const found = source.match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
      if (!found) throw new Error(`upstream has no ${name}`);
      return found[0].replace(/^export /, "");
    })
    .join("\n");

const banner = read("apps/web/src/components/chat/ProviderStatusBanner.tsx");
const models = read("apps/web/src/providerModels.ts");

// The elements as plain objects, the translations as they are with English.
const program = `
const h = (tag: any, props: any, ...children: any[]) => ({ tag, props: props ?? {}, children });
function msg(strings: any, ...values: any[]): string {
  if (typeof strings === "string") return strings;
  return strings.reduce((all: string, part: string, i: number) =>
    all + part + (i < values.length ? Object.values(values[i])[0] : ""), "");
}
const mSource = (text: string) => text;
const Fragment = "Fragment", T = "T", Button = "Button", InlineCodeText = "InlineCodeText";
const InfoIcon = "info", KeyRoundIcon = "key", BotOffIcon = "bot-off", TriangleAlertIcon = "triangle", CircleAlertIcon = "circle";
const ProviderWelcomeSetupButton = "SetUp", ProviderStatusRefreshButton = "Refresh";
${pick(models, ["formatProviderDriverKindLabel"])}
${pick(banner, ["getIncompatibleVersion", "getProviderStatusBannerKey", "hasProviderSetup", "welcomeSetupFor", "getProviderStatusMessage", "providerStatusBannerItem"])}
export { providerStatusBannerItem };
`;

const dir = mkdtempSync(join(tmpdir(), "provider-banner-"));
let providerStatusBannerItem;
try {
  const file = join(dir, "banner.mjs");
  writeFileSync(file, transformSync(program, { loader: "tsx", jsxFactory: "h", jsxFragment: "Fragment" }).code);
  ({ providerStatusBannerItem } = await import(file));
} finally {
  rmSync(dir, { recursive: true, force: true });
}

// The words of the buttons, as the two components write them.
const buttons = (node, status, found = []) => {
  if (Array.isArray(node)) node.forEach((one) => buttons(one, status, found));
  else if (node?.tag === "SetUp") found.push(`Set up ${node.props.providerName}`);
  else if (node?.tag === "Refresh") found.push("Refresh");
  else if (node?.tag === "Button") found.push(node.children.flatMap((one) => one.children ?? [one]).join(""));
  else if (node?.children) buttons(node.children, status, found);
  return found;
};

let seed = 41;
const pickOne = (all) => all[(seed = (seed * 48271) % 2147483647) % all.length];
const cases = [];
for (let n = 0; n < 220; n += 1) {
  const driver = pickOne(["codex", "claudeAgent", "antigravity", "acpRegistry", "openCode"]);
  const status = {
    instanceId: "work",
    driver,
    displayName: pickOne([undefined, "Work", "  "]),
    enabled: true,
    installed: pickOne([true, true, false]),
    status: pickOne(["ready", "warning", "error", "disabled", "warning", "error"]),
    auth: { status: pickOne(["authenticated", "unauthenticated", "unknown"]) },
    models: pickOne([[], [{ slug: "m" }]]),
  };
  const version = pickOne([undefined, "1.2.0"]);
  if (version) status.version = version;
  const message = pickOne([undefined, undefined, "It did not start."]);
  if (message) status.message = message;
  const setup = pickOne([undefined, { canAuthenticate: true }, { canInstall: true }, { canAuthenticate: false }]);
  if (setup) status.setup = setup;
  const advisory = pickOne([undefined, undefined, { status: "broken", message: "This one loses threads." },
    { status: "broken", message: null }, { status: "unsupported", message: "Update it." }]);
  if (advisory) status.compatibilityAdvisory = advisory;
  const environment = pickOne(["devbox", "", undefined]);
  const item = providerStatusBannerItem({
    environmentId: "here",
    environmentLabel: environment,
    onDismiss: () => {},
    onOpenProviderSetup: () => {},
    onOpenTerminal: () => {},
    status,
  });
  cases.push({
    provider: status,
    environment: environment ?? "",
    expected: item && {
      key: item.id.slice("provider-status:".length),
      variant: item.variant,
      icon: item.icon.tag,
      title: item.title,
      words: typeof item.description === "string" ? item.description : item.description.props.text,
      buttons: buttons(item.actions, status),
      dismiss: item.dismissLabel,
    },
  });
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/provider_banner.json", import.meta.url), `${JSON.stringify(cases)}\n`);
const said = cases.filter((one) => one.expected);
console.log(`${cases.length} providers, ${said.length} said, ${new Set(said.map((one) => one.expected.title)).size} titles`);

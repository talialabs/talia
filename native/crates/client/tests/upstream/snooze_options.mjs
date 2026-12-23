// Writes expected/snooze_options.json: what the web app's own code says of the snooze choices as they
// are edited, and where its "Clone into host folders" puts a clone. Needs
// `. scripts/upstream-env.sh`, then `node snooze_options.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

process.env.TZ = "UTC";
const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const changed = execFileSync("git", ["-C", upstream, "diff", "--name-only", "HEAD", WEB, "--",
  "packages/client-runtime/src/operations/projects.ts", "packages/shared/src/cloneUrl.ts",
  "packages/shared/src/path.ts", "packages/client-runtime/src/state/threadSettled.ts",
  "apps/web/src/components/settings/SnoozePresetsSettings.logic.ts"]).toString().trim();
if (changed) throw new Error(`differs from the web commit: ${changed}`);
const load = (path) => import(join(upstream, path));
// The web app writes its sentences through this.
await load("packages/shared/src/testing/i18n.ts");
const settled = await load("packages/client-runtime/src/state/threadSettled.ts");
const logic = await load("apps/web/src/components/settings/SnoozePresetsSettings.logic.ts");
const projects = await load("packages/client-runtime/src/operations/projects.ts");
const { cloneUrlRepositoryPath } = await load("packages/shared/src/cloneUrl.ts");

// As the native app says a time of day.
const time = new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit" });
const formatTime = (date) => time.format(date).replace(/\u202f/g, " ");
const options = { formatTime, locale: "en-US" };

const after = (minutes) => ({ kind: "after", minutes });
const at = (day, clock) => ({ kind: "at", day, time: clock });
const LISTS = [
  [after(60), after(180), at("today", "18:00"), at("tomorrow", "09:00"), at("monday", "09:00")],
  [at("monday", "09:00"), at("today", "08:00"), after(45), after(2880), at("saturday", "09:00")],
  [after(60), after(60), at("today", "11:00"), at("tomorrow", "00:00"), at("tuesday", "09:00")],
  [at("sunday", "23:59"), at("wednesday", "00:00"), after(43200), after(90), at("friday", "12:00")],
  [at("today", "00:00")],
  [],
];
// A Tuesday at ten, a Sunday late at night, and a Monday at noon.
const TIMES = ["2026-12-22T10:00:00.000Z", "2026-12-27T23:30:00.000Z", "2027-01-04T12:00:00.000Z"];

const menus = [];
for (const list of LISTS) {
  for (const when of TIMES) {
    const now = new Date(when);
    // The same lines as `SnoozePresetList`.
    const seenIds = new Set();
    const seenWakes = new Set();
    const previews = list.map((preset) => {
      const resolved = settled.resolveSnoozePreset(preset, now, formatTime, undefined, "en-US");
      if (resolved === null) return { text: "Passed for today" };
      if (seenIds.has(resolved.id)) return { text: "Duplicate of an option above" };
      if (seenWakes.has(resolved.snoozedUntil)) return { text: "Same time as an option above" };
      seenIds.add(resolved.id);
      seenWakes.add(resolved.snoozedUntil);
      return { label: resolved.label, when: resolved.whenLabel };
    });
    const menu = settled.resolveSnoozePresets(now, { presets: list, ...options });
    const repeated = new Set(menu.map((one) => one.label).filter((label, i, all) => all.indexOf(label) !== i));
    const names = menu.map((one) => (repeated.has(one.label) ? `${one.label} ${one.whenLabel}` : one.label));
    const order = logic.sortSnoozeRows(list, list.map((_, i) => i), now).keys;
    menus.push({ now: when, list, previews, menu: names, order });
  }
}

const URLS = [
  "git@github.com:owner/repo.git", "https://github.com/owner/repo", "https://github.com/owner/repo.git/",
  "ssh://git@gitlab.com:2222/group/sub/repo.git", "https://user:pw@bitbucket.org/owner/repo.git",
  "https://dev.azure.com/org/project/_git/repo", "git@ssh.dev.azure.com:v3/org/Project/My%20Repo",
  "https://github.com/owner/My%20Repo", "https://github.com/owner/repo.git?ref=main#readme",
  "git@forge.example:team/spec#2026.git", "ssh://git@forge.example/team#1/spec#2026.git",
  "ssh://git@forge.example/a%/b.git", "https://forge.example/a%/b.git", "https://forge.example/a%ff/b.git",
  "https://github.com/owner/../../repo", "ssh://git@forge.example/repos#2026/..", "/srv/git/repo.git",
  "C:\\src\\repo.git", "C:/src/repo.git", "file:///srv/repo.git", "~/git/repo", "../repo", "repo",
  "github.com:owner/repo.git?ref=main", "github.com:repo.git", "host:owner/repo?x=1", "host:owner/?a=b",
  "host:owner/repo.git?a=b.git", "host:owner/what?", "host:owner/what?/", "host:a?b/repo",
  "https://[::1]/owner/repo", "https://github.com/con/repo", "https://github.com/owner/COM1.git",
  "https://github.com/owner/lpt0 .txt", "https://github.com/owner/repo.", "https://github.com/owner/a:b",
  "https://github.com/owner/a%3Ab", "https://github.com/a%2F..%2Fb/repo", "  https://github.com/owner/repo.git  ",
  "HTTPS://github.com/owner/repo", "http://github.com/repo", "https://github.com/", "https://github.com:8443/o/r",
  "git@host://owner/repo", "https://github.com/日本/倉庫.git", "owner/repo",
];
const clones = URLS.map((url) => ({
  url,
  path: cloneUrlRepositoryPath(url),
  plain: projects.getCloneDirectoryPath(url, false),
  host: projects.getCloneDirectoryPath(url, true),
}));
const destinations = ["~/code/", "C:\\Users\\me\\ghq\\", "/srv/"].map((base) => ({
  base,
  path: projects.getCloneDestinationPath(base, projects.getCloneDirectoryPath("git@github.com:owner/repo.git", true)),
}));

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/snooze_options.json", import.meta.url),
  JSON.stringify({ menus, clones, destinations }, null, 1) + "\n");

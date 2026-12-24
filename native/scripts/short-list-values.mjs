#!/usr/bin/env node
// Reads the sizes, gaps, shares and times of the short thread list out of the refurnish fork's
// sources and writes them, each with its line there, to crates/app/src/short_list/values.rs.
//   node scripts/short-list-values.mjs            writes the file
//   node scripts/short-list-values.mjs --check    fails where the file is not what the sources say
// REFURNISH is a checkout of the fork at COMMIT.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const COMMIT = "121103fdb0";
const ROOT = process.env.REFURNISH ?? join(homedir(), "code/refurnish");
const OUT = join(dirname(fileURLToPath(import.meta.url)), "../crates/app/src/short_list/values.rs");
const head = execFileSync("git", ["-C", ROOT, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();
if (!head.startsWith(COMMIT)) throw new Error(`${ROOT} is at ${head}, not ${COMMIT}`);

const WEB = "apps/web/src";
const FILES = {
  row: `${WEB}/components/sidebar/SidebarThreadRow.tsx`,
  layout: `${WEB}/components/sidebar/sidebarRowLayout.ts`,
  top: `${WEB}/components/sidebar/SidebarThreadHeader.tsx`,
  markers: `${WEB}/components/sidebar/SidebarListMarkers.tsx`,
  group: `${WEB}/components/sidebar/SidebarThreadGroup.tsx`,
  draft: `${WEB}/components/sidebar/SidebarDraftBlock.tsx`,
  header: `${WEB}/components/ui/collapsible-section-header.tsx`,
  sidebar: `${WEB}/components/Sidebar.tsx`,
  favicon: `${WEB}/components/ProjectFavicon.tsx`,
  monogram: `${WEB}/components/ProjectMonogram.tsx`,
  box: `${WEB}/components/ui/sidebar.tsx`,
  classic: `${WEB}/classicLayout.css`,
  css: `${WEB}/index.css`,
};
const sources = Object.fromEntries(
  Object.entries(FILES).map(([name, path]) => [name, readFileSync(join(ROOT, path), "utf8")]),
);

/** Where `token` stands in the first piece of the file that starts at `from`. */
function at(file, from, token) {
  const text = sources[file];
  const start = text.indexOf(from);
  if (start < 0) throw new Error(`${FILES[file]}: no "${from}"`);
  const found = text.indexOf(token, start);
  if (found < 0) throw new Error(`${FILES[file]}: no "${token}" after "${from}"`);
  const between = text.slice(start, found).split("\n").length;
  if (between > 45) throw new Error(`${FILES[file]}: "${token}" is ${between} lines after "${from}"`);
  return text.slice(0, found).split("\n").length;
}

/** What a class of Tailwind comes to, in points at the default font size, or as a share. */
function measure(token) {
  const name = token.replace(/^([a-z-]+:)+/, "");
  const arbitrary = /\[([\d.]+)rem\]$/.exec(name);
  if (arbitrary) return Number(arbitrary[1]) * 16;
  const share = /-(\d+)\/(\d+)$/.exec(name);
  if (share && /^max-w-/.test(name)) return Number(share[1]) / Number(share[2]);
  const alpha = /\/(\d+)$/.exec(name) ?? /^opacity-(\d+)$/.exec(name);
  if (alpha) return Number(alpha[1]) / 100;
  if (/-px$/.test(name) || name === "border") return 1;
  const steps = /-([\d.]+)$/.exec(name);
  if (steps) return Number(steps[1]) * 4;
  throw new Error(`cannot read "${token}"`);
}

const values = [];
const section = (words) => values.push({ section: words });
const add = (name, value, about, file, line) => values.push({ name, value, about, file, line });
/** The class `token`, which stands after `from`. */
const tw = (name, about, file, from, token) =>
  add(name, measure(token), about, file, at(file, from, token));
/** The first group of `pattern`, a number, after `from`; `times` for its unit. */
function read(name, about, file, from, pattern, times = 1) {
  const text = sources[file];
  const start = text.indexOf(from);
  const found = start < 0 ? null : pattern.exec(text.slice(start));
  if (!found) throw new Error(`${FILES[file]}: no ${pattern} after "${from}"`);
  const line = at(file, from, found[0]);
  add(name, Math.round(Number(found[1]) * times * 1000) / 1000, about, file, line);
}

section("The list.");
tw("BETWEEN", "Between two rows, and between a row and a heading.", "sidebar", '"relative flex flex-col gap-px"', "gap-px");
read("LIST_INSET", "Around the list.", "css", "--sidebar-content-inset", /--sidebar-content-inset: ([\d.]+)rem/, 16);
read("CORNER", "`--radius`, of which a row's corner is what `CORNER_LESS` leaves.", "css", "--radius: ", /--radius: ([\d.]+)rem/, 16);
read("CORNER_LESS", "`rounded-md`.", "css", "--radius-md", /--radius-md: calc\(var\(--radius\) - (\d+)px\)/);
{
  const found = /h-\[calc\(1rem\+2px\)\]/.exec(sources.markers);
  if (!found) throw new Error("no gap of the drag boundary");
  add("AFTER_PINNED", 18, "The room between Pinned and the first group, where a group is pinned.", "markers", at("markers", "export function SidebarDragBoundary", found[0]));
}

read("FADE", "The list fades out so far towards an edge it runs on past.", "box", "function SidebarContent", /\[--fade-size:([\d.]+)rem\]/, 16);

section("The first row.");
tw("TOOL", "Search, the project filter, a new thread.", "top", "export function SidebarHeaderIconButton", "size-7");
const field = '"flex h-8 min-w-0 flex-1 items-center';
tw("FIELD", "The open search field.", "top", field, "h-8");
tw("FIELD_GAP", "", "top", field, "gap-2");
tw("FIELD_ICON", "", "top", '<SearchIcon className="size-4', "size-4");
tw("FIELD_SIGN", "The clock and the cross in it.", "top", "<HistoryIcon", "size-3");
read("AFTER_WAYS", "Between Forward and the field.", "classic", '[data-app-sidebar][data-has-history-controls="true"]', /\* 3 \+ ([\d.]+)rem/, 16);

section("A heading of a section.");
tw("HEADING", "", "header", '"flex h-8 w-full cursor-pointer', "h-8");
tw("HEADING_OUT", "", "markers", '"relative mx-0.5 h-8"', "mx-0.5");
tw("HEADING_IN", "", "header", 'variant === "panel"', "px-2");
tw("COUNT_GAP", "", "markers", '"ms-1.5 text-inbox-detail', "ms-1.5");
tw("COUNT_INK", "The number beside the word.", "markers", '"ms-1.5 text-inbox-detail', "opacity-80");
{
  // Tailwind's own `text-xs`, which her style sheet leaves as it is.
  if (/--text-xs\b/.test(sources.css)) throw new Error("text-xs has a size of its own");
  const from = '"flex h-8 w-full cursor-pointer';
  add("HEADING_SIZE", 12, "", "header", at("header", from, "text-xs"));
  add("HEADING_LINE", 16, "", "header", at("header", from, "text-xs"));
}
tw("CLOSED_INK", "The word of a closed section.", "header", "plain && !expanded", "text-sidebar-muted-foreground/60");

section("A row.");
{
  const found = /SIDEBAR_INBOX_ROW_HEIGHT_REM = \(([\d + ]+)\) \/ 16/.exec(sources.layout);
  if (!found) throw new Error("no height of a row");
  const sum = found[1].split("+").reduce((all, one) => all + Number(one), 0);
  add("ROW", sum, "Every row has two lines.", "layout", at("layout", found[0], found[0]));
}
read("ROW_IN", "", "classic", '[data-row-style="inbox"]', /--sidebar-row-content-inset: ([\d.]+)rem/, 16);
const content = "export function SidebarInboxRowContent";
tw("ROW_TOP", "", "row", content, "py-1.5");
tw("MARK_GAP", "Between the mark and the words.", "row", content, "gap-2");
tw("MARK", "The mark's column.", "row", content, "w-2.5");
tw("TITLE_LINE", "", "row", content, "h-[1.125rem]");
tw("TITLE_GAP", "Between the title and what stands at its end.", "row", '"flex h-[1.125rem] min-w-0 gap-2"', "gap-2");
tw("PIN_GAP", "", "row", '"flex min-w-0 flex-1 items-center gap-1.5', "gap-1.5");
tw("SECOND_LINE", "", "row", '"relative flex h-4 min-w-0', "h-4");
tw("SECOND_GAP", "", "row", '"relative flex h-4 min-w-0', "gap-1.5");
read("TITLE_SIZE", "", "css", "--text-inbox-title", /--text-inbox-title: ([\d.]+)rem/, 16);
read("SMALL_SIZE", "Everything in a row but its title.", "css", "--text-inbox-detail", /--text-inbox-detail: ([\d.]+)rem/, 16);
{
  const found = "transition-colors";
  // Tailwind's own time for a transition that names none.
  add("TITLE_FADE", 0.15, "Its colour goes from one to the other in so many seconds.", "row", at("row", "export function inboxTitleClassName", found));
}
tw("QUIET_INK", "The title of a row that asks for nothing.", "row", "export function inboxTitleClassName", "text-sidebar-foreground/80");
tw("INSET", "How far a row stands in under its group's heading.", "row", "// One step in: the row's mark", "ps-4.5");

section("The marks.");
const mark = "export function InboxRowMark";
tw("DOT", "", "row", 'aria-hidden className={cn("size-1.5', "size-1.5");
tw("RING", "", "row", mark, "size-2.5");
tw("RING_INK", "", "row", mark, "border-sidebar-foreground/25");
tw("RING_ARC", "A quarter of the ring, while it turns.", "row", mark, "border-t-sidebar-foreground/80");
tw("NO_WIFI", "", "row", mark, "size-3");

{
  const found = /WifiOffIcon/.exec(sources.row) && "animate-spin";
  add("TURN", 1, "One turn of the ring, in seconds (`animate-spin`).", "row", at("row", mark, found));
  values.push({ name: "TURN_RATE", value: 24, own: ["How often a second the ring is drawn while it turns. Without a rate the window would draw at the", "display's for as long as any agent works."] });
}

section("The second line.");
tw("ICON", "The project's.", "row", "fallbackProjects={projectIconFallbacks}\n                      className=\"size-3.5", "size-3.5");
tw("CHILD_PART", "At most so much of the line is the title of the thread below that asks.", "row", "The child is named, but the ask", "max-w-1/2");
tw("CHILD_GAP", "", "row", "{childAsk ? (", "gap-1");
tw("MACHINE_PART", "At most so much of the line is the machine's name.", "row", "data-inbox-row-end", "max-w-2/5");
tw("BADGES_PART", "And the badges that take its place.", "row", "data-inbox-row-end", "max-w-3/5");
tw("BADGES_GAP", "", "row", "data-inbox-row-links\n", "gap-1.5");
read("BADGES_INK", "", "classic", "[data-sidebar-row]:is(:hover, :focus-visible, :focus-within) [data-inbox-row-links]", /opacity: ([\d.]+)/);
read("BADGES_FADE", "In seconds.", "classic", "[data-inbox-row-links] {", /transition: opacity (\d+)ms/, 0.001);

{
  // In the light both are white.
  const from = "--sidebar-row-hover: color-mix(in srgb, var(--contrast-foreground) 8%";
  const share = (name) => {
    const text = sources.css;
    const found = new RegExp(`--sidebar-row-${name}: color-mix\\(in srgb, var\\(--contrast-foreground\\) (\\d+)%`).exec(text.slice(text.indexOf(from)));
    if (!found) throw new Error(`no --sidebar-row-${name} in the dark`);
    return [Number(found[1]), found[0]];
  };
  const [open] = share("active");
  const [selected, token] = share("selected");
  add("SELECTED_PART", Math.round((selected / open) * 1000) / 1000, "In the dark a selected row has so much of the open one's ground.", "css", at("css", from, token));
}

section("What stands at the end of the title.");
const slot = "const renderStatusSlot";
tw("PIN", "", "row", "const pinIndicator = showPin", "size-3");
tw("PIN_INK", "", "row", "const pinIndicator = showPin", "text-muted-foreground/65");
tw("CONTROL_IN", "", "row", "aria-label={gt`Settle thread`}", "px-1.5");
tw("CONTROL_GAP", "", "row", "aria-label={gt`Settle thread`}", "gap-1");
tw("CONTROL_OUT", "Settle reaches so far over the row's inner edge.", "row", "aria-label={gt`Settle thread`}", "-mr-1.5");
tw("CONTROL_ICON", "", "row", "aria-label={gt`Settle thread`}", "size-3.5");
tw("DISCARD_IN", "Beside \"Discard draft\" of a new thread.", "draft", "aria-label={gt`Discard draft`}", "px-1");

section("A row of Snoozed and Settled.");
const slim = '"flex h-9 items-center gap-2.5 px-2.5"';
tw("SLIM", "", "row", slim, "h-9");
tw("SLIM_IN", "", "row", slim, "px-2.5");
tw("SLIM_GAP", "", "row", slim, "gap-2.5");
tw("SLIM_ICON", "", "row", "DIMMED_PROJECT_ICON_CLASS_NAME,\n", "size-4");
tw("WAKE_ICON", "", "row", "text-info-foreground tabular-nums", "size-3");
tw("WAKE_GAP", "", "row", 'variantAction === "unsnooze" && props.snoozeWakeLabelText', "gap-1");

section("A group.");
const group = "asSection\n            ?";
tw("GROUP", "", "group", 'props.branches ? "h-9 pt-1"', "h-8");
tw("GROUP_IN", "", "group", 'props.branches ? "ps-1.5 pe-2.5"', "ps-2");
tw("GROUP_GAP", "Of a group that is a section.", "group", group, "gap-1.5");
tw("GROUP_ICON", "", "group", "<ThreadGroupIcon", "size-3.5");
tw("PINNED_GROUP_GAP", "Of one in Pinned.", "group", group, "gap-2");
tw("PINNED_GROUP_ICON", "", "group", "<ThreadGroupIcon", "size-4");
read("EMOJI", "A group's emoji, as a share of its square.", "favicon", "if (emoji) {", /text-\[length:(\d+)cqh\]/, 0.01);
read("LETTERS", "A group's letters, as a share of its square of 16.", "monogram", 'textAnchor="middle"', /fontSize="([\d.]+)"/, 1 / 16);
tw("PINNED_GROUP_INK", "", "group", group, "text-sidebar-foreground/75");
tw("CHEVRON", "", "group", "<ChevronDownIcon", "size-3");
tw("ASKS_INK", "The name of a closed group with something in it that waits.", "group", group, "text-sidebar-foreground/80");
tw("GROUP_MENU", "How far the button of the group's menu stands from the edge.", "group", "Sits over the count", "sm:right-1");

section("While a row is dragged.");
const verb = '"pointer-events-none ms-auto inline-flex';
tw("VERB_GAP", "Between the sign and the word for what letting go does.", "row", verb, "gap-1");
tw("VERB_ICON", "", "row", "const dropVerbBadge", "size-3");
const lifted = "props.sortable?.isDragging &&\n";
tw("LIFTED_LINE", "", "row", lifted, "ring-sidebar-foreground/10");
tw("LIFTED_TINT", "", "row", lifted, "before:bg-sidebar-foreground/5");
const box = '"absolute inset-x-0 top-0 flex h-9';
tw("SLOT", "The box of a section that is empty.", "markers", box, "h-9");
tw("SLOT_TINT", "", "markers", box, "bg-sidebar-foreground/5");
tw("SLOT_TINT_THERE", "Where the row goes there.", "markers", box, "bg-sidebar-foreground/10");
tw("SETTLED_INK", "The word Settled, while the row goes elsewhere.", "header", "emphasized:", "text-sidebar-foreground/80");

section("The button that shows more.");
tw("MORE", "", "sidebar", "const REVEAL_ROW_CLASS_NAME", "h-9");
tw("MORE_ICON", "", "sidebar", 'data-sidebar-row="settled:more"', "size-4");

const hash = createHash("sha256");
for (const name of Object.keys(FILES)) hash.update(sources[name]);
const number = (value) => (Number.isInteger(value) ? `${value}.0` : String(value));
const lines = [
  `//! The short list's sizes, gaps, shares and times, as the \`refurnish\` fork of the web app has`,
  `//! them at \`${COMMIT}\`. Written by \`native/scripts/short-list-values.mjs\` from its sources`,
  `//! (sha256 of them: ${hash.digest("hex").slice(0, 32)}); not by hand.`,
];
for (const one of values) {
  if (one.section) {
    lines.push("", `// ${one.section}`, "");
    continue;
  }
  // The app's own, which the fork has not.
  if (one.own) {
    lines.push(...one.own.map((words) => `/// ${words}`));
    lines.push(`pub(super) const ${one.name}: f32 = ${number(one.value)};`);
    continue;
  }
  const where = `\`${FILES[one.file].split("/").pop()}:${one.line}\``;
  lines.push(`/// ${one.about ? `${one.about} ` : ""}${where}.`.replace("`..", "`."));
  lines.push(`pub(super) const ${one.name}: f32 = ${number(one.value)};`);
}
const written = `${lines.join("\n")}\n`;
if (process.argv.includes("--check")) {
  if (readFileSync(OUT, "utf8") !== written) {
    console.error("short_list/values.rs is not what the sources say; run this without --check");
    process.exit(1);
  }
} else {
  writeFileSync(OUT, written);
}

// Works in a browser's tab as an agent does, by the server's own tools:
//   node native/looks/agent.mjs <the thread's MCP config> <address of web-linux/tabs-serve.py> <folder for pictures>
// claude.mjs writes the config where LOOKS_AGENT says. Every line says what holds or what does not, and the last
// one is "done" once everything was tried. With "call <tool> <json> …" in the place of the address it only calls these.
import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const [config, site, out, ...rest] = process.argv.slice(2);
const servers = JSON.parse(readFileSync(config, "utf8")).mcpServers;
const { url, headers } = Object.values(servers).find((one) => one.url);
let session;
let asked = 0;
async function send(method, params, isNote) {
  const id = isNote ? undefined : ++asked;
  const response = await fetch(url, {
    method: "POST",
    headers: { ...headers, "content-type": "application/json", accept: "application/json, text/event-stream", ...(session && { "mcp-session-id": session }) },
    body: JSON.stringify({ jsonrpc: "2.0", method, params, id }),
  });
  session ??= response.headers.get("mcp-session-id");
  const text = await response.text();
  const lines = text.startsWith("{") ? [text] : text.split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5));
  for (const line of lines) {
    const answer = JSON.parse(line);
    if (!isNote && answer.id === id) return answer;
  }
}
await send("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "looks", version: "1" } });
await send("notifications/initialized", {}, true);

let last = 0;
/** What the tool says as text, and its picture. */
async function call(name, args = {}) {
  const since = Date.now();
  const { result, error } = await send("tools/call", { name, arguments: args });
  last = Date.now() - since;
  const parts = result?.content ?? [];
  const text = parts.filter((part) => part.type === "text").map((part) => part.text).join("\n") || JSON.stringify(error ?? null);
  const picture = parts.find((part) => part.type === "image");
  let value;
  try {
    value = JSON.parse(text);
  } catch {}
  return { text, value, picture, failed: Boolean(error || result?.isError) };
}
const keep = (name, { picture }) => picture && writeFileSync(join(out, `${name}.png`), Buffer.from(picture.data, "base64"));

if (site === "call") {
  const all = [out, ...rest];
  while (all.length) {
    const [name, args] = all.splice(0, 2);
    const { text, picture } = await call(name, JSON.parse(args ?? "{}"));
    console.log(`== ${name} ${last} ms${picture ? " and a picture" : ""}\n${text.slice(0, Number(process.env.MOST ?? 3000))}`);
  }
  process.exit(0);
}

const holds = (what, is, more) => console.log(`${is ? "ok     " : "FAILED "} agent: ${what} (${last} ms)${is ? "" : `: ${String(more).slice(0, 600)}`}`);
const run = async (expression, tabId) => {
  const answer = await call("preview_evaluate", { expression, tabId });
  return answer.value !== undefined && answer.value !== null && typeof answer.value === "object" && "value" in answer.value ? answer.value.value : (answer.value ?? answer.text);
};
const said = (tabId) => run("[...document.querySelectorAll('#said li')].map((one) => one.textContent).join('|')", tabId);
/** Asks until it is so. */
async function comes(what, ask, is) {
  let answer;
  for (let tries = 0; tries < 20; tries++) {
    answer = await ask();
    if (is(answer)) return holds(what, true);
    await delay(250);
  }
  holds(what, false, typeof answer === "string" ? answer : JSON.stringify(answer));
}
const act = async (what, action, words) => {
  const { text, failed } = await call("preview_act", action);
  if (failed) return holds(what, false, text);
  await comes(what, () => said(), (list) => String(list).includes(words));
};

const opened = await call("preview_open", { url: `${site}/agent`, show: process.env.SHOW === "1" });
holds("a page opens", opened.value?.url === `${site}/agent` && opened.value.loading === false && !opened.failed, opened.text);
// The answer waits a quarter of a second for the title, and a page's first script can take longer.
const title = async () => (await call("preview_status")).value?.title;
const arrived = ({ value, failed }) => !failed && value?.url === `${site}/two` && value.loading === false;
await comes("and has its title", title, (is) => is === "Harbour desk");
// The page says itself what draws it. In the server's Chromium every other step would prove nothing of the app.
const engine = await run("('userAgentData' in navigator ? 'Chromium: ' : '') + navigator.userAgent");
const isTheApps = /AppleWebKit\/605/.test(engine) && !/Chrom/.test(engine);
holds("it is the app's, not a browser of the server's", isTheApps, engine);
if (!isTheApps) process.exit(1);
const tab = opened.value?.tabId;
let shot = await call("preview_snapshot", { includeImage: true });
keep("agent-first", shot);
holds("the page is read, and its picture is there", shot.text.includes("Log it") && Boolean(shot.picture), shot.text);
holds("the password is not", !shot.text.includes("lamp oil"), shot.text);
holds("what it logs is", shot.text.includes("the desk is open"), shot.text);
await act("a button is pressed", { action: "click", locator: "role=button[name='Log it']" }, "Log it true");
await call("preview_act", { action: "type", selector: "#ship", text: "Möwe ж", clear: true });
await act("words are typed, and Enter", { action: "press", key: "Enter" }, "ship Möwe ж true");
await act("a choice is made", { action: "select", selector: "#berth", values: ["South"] }, "berth South");
await call("preview_act", { action: "hover", selector: "#hover" });
await comes("the pointer rests on something", () => run("getComputedStyle(tip).visibility"), (is) => is === "visible");
await act("a part of the page is scrolled", { action: "scroll", selector: "#box", deltaY: 120 }, "scrolled");
await act("something below is scrolled to and pressed", { action: "click", selector: "#deep" }, "Below true");
await act("a key that the page has no use for is its own", { action: "press", key: "k" }, "key k");
await act("also one of the app's shortcuts", { action: "press", key: "w", modifiers: ["Meta"] }, "key Meta+w");
await act("a frame is worked in", { action: "click", locator: "iframe >> internal:control=enter-frame >> role=button[name='Signal']" }, "frame signal true");
await run("setTimeout(() => say('the tide turns'), 400), 0");
const waited = await call("preview_wait_for", { text: "the tide turns", timeoutMs: 5000 });
holds("it is waited for", !waited.failed, waited.text);
holds("a script is run", (await run("await Promise.resolve([1, 'zwei', null])"))?.[1] === "zwei", "");
const thrown = await call("preview_evaluate", { expression: "throw new Error('broken')" });
holds("and says what went wrong", thrown.text.includes("Error: broken"), thrown.text);

await call("preview_act", { action: "click", selector: "#ask" });
const asks = await call("preview_status");
holds("a question of the page is told", asks.text.includes("Light the lamp?"), asks.text);
await call("preview_dialog", { accept: true });
await comes("and answered", () => said(), (list) => String(list).includes("answered true"));

await call("preview_resize", { mode: "preset", preset: "iphone-se" });
await comes("the page is as large as a phone", () => run("innerWidth"), (width) => width === 375);
keep("agent-phone", await call("preview_snapshot", { includeImage: true }));
await call("preview_resize", { mode: "freeform", width: 900, height: 700 });
// A page that is drawn small may lose some points of its height. Where the scroll bars always show, WebKit takes theirs
// from the width that a media query sees, but not from innerWidth: so without them, for as long as it is measured.
const measured = `(() => {
  const root = document.documentElement, before = root.style.overflow, barred = root.clientWidth;
  root.style.overflow = 'hidden';
  const inside = root.clientWidth, is = matchMedia('(width: 900px)').matches;
  root.style.overflow = before;
  return [innerWidth, innerHeight, is, inside, barred].join(' ');
})()`;
await comes("and as large as is asked", () => run(measured), (size) => {
  const [width, height, is, inside] = String(size).split(" ");
  return width === "900" && height > 693 && height <= 700 && is === "true" && inside === "900";
});
await call("preview_resize", { mode: "fill" });
await call("preview_set_appearance", { colorScheme: "dark" });
await comes("the page is told to be dark", () => run("matchMedia('(prefers-color-scheme: dark)').matches"), (is) => is === true);
shot = await call("preview_snapshot", { includeImage: true });
keep("agent-dark", shot);
await call("preview_set_appearance", { colorScheme: "system" });

const went = await call("preview_navigate", { url: `${site}/two` });
holds("it goes to another page", arrived(went), went.text);
await comes("and has its title there", title, (is) => is === "Two");
await run("history.back()");
await comes("and back", () => run("document.title"), (title) => title === "Harbour desk");
const nowhere = await call("preview_navigate", { url: "http://127.0.0.1:59999/" });
holds("a page that is not there is told", /ERR_CONNECTION_REFUSED|refused/i.test(nowhere.text), nowhere.text);
const under = await call("preview_evaluate", { expression: "document.title" });
holds("and the one below it is not worked in", under.failed && !under.text.includes("Harbour"), under.text);
shot = await call("preview_snapshot", { includeImage: true });
holds("nor read", !shot.failed && shot.text.includes("loadError") && !shot.text.includes("Harbour"), shot.text);
await call("preview_navigate", { url: `${site}/agent` });
await call("preview_act", { action: "type", selector: "#ship", text: "Tern", clear: true });
// The list of a page's choices would hold the whole app on a Mac.
await call("preview_act", { action: "click", selector: "#berth" });
await act("a list that is pressed holds nobody", { action: "click", locator: "role=button[name='Log it']" }, "Log it true");
const asking = call("preview_evaluate", { expression: "ask.click()" });
await delay(1500);
const still = await call("preview_status");
holds("a question that a script opens stays open", still.text.includes("Light the lamp?"), still.text);
await call("preview_dialog", { accept: true });
await asking;
await comes("and the page is as it was", () => run("ship.value + ' ' + said.lastChild.textContent"), (is) => is === "Tern answered true");
await call("preview_act", { action: "click", selector: "#stuck" });
await delay(500);
const left = await call("preview_navigate", { url: `${site}/two` });
holds("a page that never ends is left for another", arrived(left), left.text);
await comes("and it is the other", title, (is) => is === "Two");
await call("preview_navigate", { url: `${site}/agent` });
await call("preview_act", { action: "click", selector: "#stuck" });
await delay(500);
await call("preview_evaluate", { expression: "1" });
await comes("a page that never ends is there again", () => run("document.title"), (title) => title === "Harbour desk");
await run("addEventListener('pagehide', () => { for (;;); }), 0");
const bye = await call("preview_navigate", { url: `${site}/two` });
if (!arrived(bye)) await call("preview_navigate", { url: `${site}/two` });
await comes("a page whose farewell never ends is left too", () => run("document.title"), (title) => title === "Two");
// Files. The server runs on this computer too: what a page downloads lies where the list says, and it is given what lies here.
await call("preview_navigate", { url: `${site}/agent` });
const listed = async () => (await call("preview_status")).value?.downloads ?? [];
// The tab may have been worked in before, and its list goes on.
const earlier = (await listed()).map((one) => one.path);
const saved = async () => (await listed()).filter((one) => !earlier.includes(one.path));
await call("preview_act", { action: "click", selector: "#tide" });
await comes("what a page downloads is listed", saved, (all) => all.length === 1 && all[0].fileName === "tide.csv" && all[0].url === `${site}/tide.csv`);
const table = (await saved())[0]?.path;
holds("and lies where the list says", table && readFileSync(table, "utf8") === "noon,4.2", table);
const papers = [["lamp.csv", "oil,3"], ["log.txt", "all well"]].map(([name, words]) => {
  const path = resolve(out, name);
  writeFileSync(path, words);
  return path;
});
await act("a page is given two files", { action: "upload", selector: "#papers", paths: papers }, "given lamp.csv text/csv oil,3, log.txt text/plain all well");
const large = resolve(out, "large.bin");
writeFileSync(large, Buffer.alloc(20_000_000, 7));
await act("and a large one", { action: "upload", selector: "#papers", paths: [large] }, "given large.bin application/octet-stream 20000000");
const nothing = await call("preview_act", { action: "upload", selector: "#papers", paths: [resolve(out, "none.txt")] });
holds("one that is not there is told", nothing.failed && nothing.text.includes("ENOENT"), nothing.text);
const chooser = async () => (await call("preview_status")).value?.fileChooser ?? null;
await call("preview_act", { action: "click", selector: "#choose" });
await comes("a picker that the page opens is told", chooser, (is) => is?.multiple === false && is.accept === ".csv");
const both = await call("preview_act", { action: "upload", paths: papers });
holds("and takes no more than it asks for", both.failed && both.text.includes("one file"), both.text);
await act("but one", { action: "upload", paths: papers.slice(0, 1) }, "Choose true|given lamp.csv text/csv oil,3");
holds("the page did not hear how", !String(await said()).includes("none chosen"), await said());
await call("preview_act", { action: "click", selector: "#choose" });
await comes("another one is told", chooser, Boolean);
await call("preview_act", { action: "upload", paths: [] });
await comes("and left without a file", chooser, (is) => is === null);
const file = await call("preview_navigate", { url: `${site}/leads-tide` });
holds("going to a file says that it was downloaded", file.failed && file.text.includes("lists it under downloads"), file.text);
await comes("which it was", saved, (all) => all.length === 2);
// Dragging: by the engine, within a page and into a frame of it, to a place that takes nothing, and by the page alone.
// Both places have to be in sight: the button is held while the second is looked for.
await call("preview_resize", { mode: "freeform", width: 900, height: 900 });
await call("preview_navigate", { url: `${site}/agent` });
await act("something is dragged to its place", { action: "drag", source: "#crate", target: "#barge" }, "crate begins true|barge is reached|barge takes crate 7  none|crate ends move");
await act("and into a frame", { action: "drag", source: "#crate", target: "iframe >> internal:control=enter-frame >> #hold" }, "frame sees true nothing|frame takes 7");
await act("where it is not taken it stays", { action: "drag", source: "#crate", target: "#sail" }, "crate ends none");
holds("the page did not take it for a press", !String(await said()).includes("let go"), await said());
await act("a link is dragged with its address", { action: "drag", source: "#rope", target: "#barge" }, `barge takes ${site}/quay  ${site}/quay none`);
await call("preview_act", { action: "drag", source: "#crate", target: "#hull" });
await comes("a field takes the words", () => run("hull.value"), (words) => words === "crate");
await act("what the page moves itself is moved", { action: "drag", source: "#cask", target: "#sail" }, "cask rolls true to sail");
await act("and a press is a press after that", { action: "click", selector: "#crate" }, "crate is let go");
await call("preview_resize", { mode: "fill" });
// Recording: a file of the thread's, with the page alone in it.
const idle = await call("preview_recording_stop");
holds("without a recording there is none to end", idle.failed && idle.text.includes("No recording is active"), idle.text);
const begun = await call("preview_recording_start");
holds("a page is recorded", !begun.failed && begun.value?.recording === true, begun.text);
const twice = await call("preview_recording_start");
holds("once", twice.value?.startedAt === begun.value?.startedAt, twice.text);
await run("void (globalThis.tides = setInterval(() => { document.body.style.background = `hsl(${(performance.now() / 10) % 360} 60% 80%)`; }, 30))");
await call("preview_act", { action: "click", locator: "role=button[name='Log it']" });
await call("preview_act", { action: "drag", source: "#crate", target: "#barge" });
await run("clearInterval(tides), document.body.style.background = 'rgb(10, 200, 30)', 0");
const film = await call("preview_recording_stop");
keep("agent-recorded", await call("preview_snapshot", { includeImage: true }));
const filmed = film.value?.path && readFileSync(film.value.path);
holds("and the movie is there", filmed && film.value.mimeType === "video/mp4" && filmed.length === film.value.sizeBytes && filmed.length > 20_000 && filmed.toString("latin1", 4, 8) === "ftyp", film.text);
if (filmed) writeFileSync(join(out, "agent-recorded.mp4"), filmed);
// How many pictures it has, and for how long they are seen: in the table at its end.
const index = filmed ? filmed.subarray(filmed.lastIndexOf("moov")) : Buffer.alloc(0);
const box = (name, at) => (index.includes(name) ? index.readUInt32BE(index.indexOf(name) + at) : 0);
const [pictures, seconds] = [box("stsz", 12), box("mvhd", 20) / 1000];
holds("and moves", pictures > 15 && seconds > 1 && seconds < 60, `${pictures} pictures in ${seconds} s`);
console.log(`        ${pictures} pictures in ${seconds} s, ${filmed?.length} bytes`);
const gone = await call("preview_recording_stop");
holds("it ended", gone.failed && gone.text.includes("No recording is active"), gone.text);
// A page's new tab is of no agent: the list of tabs names it, and this one works in it. A window of its own is the person's.
await call("preview_navigate", { url: `${site}/agent` });
const others = async () => ((await call("preview_status")).value?.tabs ?? []).filter((one) => one.tabId !== tab);
const before = (await others()).map((one) => one.tabId);
const fresh = async () => (await others()).filter((one) => !before.includes(one.tabId));
await call("preview_act", { action: "click", selector: "#beside" });
await comes("a tab that the page opens is listed", fresh, (all) => all.length === 1 && all[0].url === `${site}/quay`);
const beside = (await fresh())[0]?.tabId;
shot = await call("preview_snapshot", { tabId: beside, includeImage: true });
keep("agent-beside", shot);
holds("it is read, with a frame that belongs to nobody", !shot.failed && shot.text.includes("Moor") && Boolean(shot.picture), shot.text);
const moored = await call("preview_act", { tabId: beside, action: "click", locator: "role=button[name='Moor']" });
holds("and worked in", !moored.failed, moored.text);
const crane = await call("preview_wait_for", { tabId: beside, locator: "iframe >> internal:control=enter-frame >> text=Crane", timeoutMs: 5000 });
holds("also in the frame", !crane.failed, crane.text);
// Without a name a call is for the tab it worked in last.
await comes("the page that opened it is as it was", () => run("document.title", tab), (is) => is === "Harbour desk");
await call("preview_act", { tabId: tab, action: "click", selector: "#apart" });
await comes("a window of its own is opened", () => said(tab), (list) => String(list).includes("Gate true"));
await run("void open('/two', 'plain')", tab);
await comes("a tab that its script opens is listed too", fresh, (all) => all.length === 2 && all.some((one) => one.url === `${site}/two`));
// What Chromium makes a window of, whether WebKit tells of it or not.
for (const [at, asked] of ["menubar=no,status=no", "popup", "scrollbars=yes", "width=0,height=0"].entries()) {
  await run(`void open('/two', 'window${at}', '${asked}')`, tab);
  await delay(1500);
  const listed = await fresh();
  holds(`a window with ${asked} is the person's alone`, listed.length === 2, JSON.stringify(listed));
}
await run("beside.focus()", tab);
const struck = await call("preview_act", { tabId: tab, action: "press", key: "Enter", modifiers: ["Shift"] });
await delay(1500);
const shifted = await fresh();
holds("and so is a link pressed with Shift", !struck.failed && shifted.length === 2, struck.text + JSON.stringify(shifted));
const status = await call("preview_status");
holds("it is the same tab all the time", status.value?.tabId === tab, status.text);
console.log("done");

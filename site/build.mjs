// Makes site/public from site/src. Needs only Node: `node site/build.mjs`.
// The font gets a hash of its content in the name, so it can be cached for ever. The style and the script stand in the pages:
// one answer from the server is enough for the first picture. _headers allows exactly these by their hash.
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { extname, basename, join } from "node:path";

const here = import.meta.dirname;
const src = join(here, "src");
const out = join(here, "public");
const logo = join(here, "../docs/design/logo");
const read = (file) => readFileSync(join(src, file), "utf8");

for (const made of ["a", "app"]) rmSync(join(out, made), { recursive: true, force: true });
mkdirSync(join(out, "a"), { recursive: true });

const names = {};
const SMALL = { wide: 1600, narrow: 1200 }; // as in close-ups
// How the picture rises into the cut: 1-(1-s)² with s = 3n²-2n³, as points between which the browser goes straight
names.rise = Array.from({ length: 33 }, (_, i) => { const n = i / 32, s = n * n * (3 - 2 * n); return +(1 - (1 - s) ** 2).toFixed(4); }).join(", ");
// {{picture name: what it shows}}: name-light.webp and -dark, and on narrow screens name-narrow-…, with their sizes
const picture = (name, alt) => {
  if (/["<]/.test(alt)) throw new Error(`the words for ${name} have a mark that ends them`);
  const size = (file) => {
    const data = readFileSync(join(src, "app", `${file}.webp`));
    if (data.toString("latin1", 12, 16) !== "VP8 ") throw new Error(`${file}.webp: its size is written another way`);
    return `width="${data.readUInt16LE(26) & 0x3fff}" height="${data.readUInt16LE(28) & 0x3fff}"`;
  };
  // Each also in a smaller size: a picture takes 4 bytes for each of its pixels once it is unpacked, which slow phones feel.
  const from = (file) => `srcset="/app/${file}-small.webp ${SMALL[file.includes("narrow") ? "narrow" : "wide"]}w, /app/${file}.webp ${size(file).match(/\d+/)[0]}w" sizes="93.2vw" ${size(file)}`;
  return `<picture><source media="(max-width: 899px) and (prefers-color-scheme: dark)" ${from(`${name}-narrow-dark`)}><source media="(max-width: 899px)" ${from(`${name}-narrow-light`)}><source media="(prefers-color-scheme: dark)" ${from(`${name}-dark`)}><img src="/app/${name}-light.webp" ${from(`${name}-light`)} loading="lazy" decoding="async" alt="${alt}"></picture>`;
};
const fill = (text) => {
  const filled = text.replace(/\{\{scroll ([\w-]+): (.+?) = (.+?)\}\}\n/g, (_, where, label, words) => { const one = scrolled(where, label, words); return one && `${one}\n`; }).replace(/\{\{row ([\w-]+): (.+?) = (.+?)\}\}/g, (_, where, label, words) => row(where, label, words)).replace(/\{\{race (r\d) ([\w-]+): (.+?) = (.+?)\}\}/g, (_, at, where, label, words) => race(at, where, label, words)).replace(/\{\{picture ([\w-]+): (.*?)\}\}/g, (_, name, alt) => picture(name, alt)).replace(/\{\{([\w.-]+)\}\}/g, (_, key) => {
    if (!(key in names)) throw new Error(`nothing to put in for {{${key}}}`);
    return names[key];
  });
  if (filled.includes("{{")) throw new Error(`not put in: ${filled.slice(filled.indexOf("{{")).slice(0, 60)}`);
  return filled;
};
const add = (file, content = readFileSync(join(src, file))) => {
  const end = extname(file);
  const hash = createHash("sha256").update(content).digest("hex").slice(0, 10);
  names[file] = `/a/${basename(file, end)}.${hash}${end}`;
  writeFileSync(join(out, names[file]), content);
};

// The last run of bench/apps, which benchmarks.mjs took over. Every number about speed on the pages comes from it.
const bench = JSON.parse(readFileSync(join(here, "benchmarks.json"), "utf8"));
const WHERE = { mac: "On a Mac", linux: "On Linux", "linux-remote": "With the server elsewhere" };
const measured = (where, label) => {
  const { sizes, groups } = bench.setups[where];
  const size = sizes.find(([name]) => name === label);
  if (size) return { shown: size.slice(1).map((n) => `${n} MB`), middle: size.slice(1), better: size[1] > size[2] ? "talia" : "T3 Code" };
  const found = groups.flatMap(({ rows }) => rows).find((one) => one.label === label);
  if (!found) throw new Error(`${where} has no row "${label}"`);
  return found;
};
// talia stands first on the pages, and second in the results. Bold is only what is clearly better.
const cells = ({ shown: [t3, talia], better }) => `<td${better === "talia" ? ' class="better"' : ""}>${talia}</td><td${better === "T3 Code" ? ' class="better"' : ""}>${t3}</td>`;
const row = (where, label, words) => `<tr><th scope="row">${words}</th>${cells(measured(where, label))}</tr>`;
// A run from before the wheel of the test kept time has no scroll rows. The next one brings them back by itself.
const OLD_WHEEL = "Scrolling is missing for now. In this run the wheel of our test turned unevenly on the Mac, and on every machine pictures counted in which the page stood still. That was wrong for both apps, so the rows, those that talia won and those that it lost, did not say which one scrolls more smoothly. New numbers come with the next full run.";
names["bench.scrolling"] = bench.old_wheel ? `<p class="note">${OLD_WHEEL}</p>` : "";
names["bench.words"] = bench.old_wheel ? " Before words are searched for, the test scrolls up, and on the Mac that was less far than it will be from the next run on: its value here can’t be compared with later ones." : "";
const scrolled = (where, label, words) => (bench.old_wheel ? "" : row(where, label, words));
const race = (at, where, label, words) => {
  const { shown: [t3, talia], better } = measured(where, label);
  if (better !== "talia") throw new Error(`"${label}" is on the front page, and talia is not better in it any more`);
  return `<div class="race ${at}"><h3>${words}</h3><p class="us"><i></i><b>${talia}</b> talia</p><p><i></i><b>${t3}</b> T3 Code</p></div>`;
};
names["bench.memory"] = measured("mac", "Memory at most, four at once").shown[1];
// The pages say in words that T3 Code is quicker at finding words in a long thread. When it is not, they need other words.
if (measured("mac", "Words found in the thread of 30,000 items").better !== "T3 Code") throw new Error("T3 Code is not clearly quicker at finding words any more: change index.html, t3-code.html and this line");
// And that it is better at "a few more rows" (t3-code.html) and "a few things" (index.html, the README), and talia in most.
const wins = [...read("pages/t3-code.html").matchAll(/\{\{row ([\w-]+): (.+?) = /g)].map(([, where, label]) => ({ label, better: measured(where, label).better }));
if (new Set(wins.filter(({ label, better }) => better === "T3 Code" && !label.startsWith("Words found")).map(({ label }) => label)).size < 2) throw new Error("T3 Code is not better at a few more rows of t3-code.html any more: change it, index.html, the README in benchmarks.mjs and this line");
const every = Object.values(bench.setups).flatMap(({ groups }) => groups.flatMap(({ rows }) => rows));
if (every.filter(({ better }) => better === "talia").length * 2 <= every.length) throw new Error("talia is not better in most rows any more: change t3-code.html and this line");
if (bench.setups.mac.machines.some(({ chip }) => !/^Apple M1\b/.test(chip))) throw new Error("not every Mac is an M1: change index.html, t3-code.html, the README in benchmarks.mjs and this line");
const races = read("races.html").trimEnd();
names.bars = [...races.matchAll(/\{\{race (r\d) ([\w-]+): (.+?) = /g)].map(([, at, where, label]) => { const { middle: [t3, talia] } = measured(where, label); return `.${at} .us { --w: ${+(100 * talia / t3).toFixed(1)}%; }`; }).join(" ");
const day = new Date(`${bench.date}T00:00:00Z`).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" });
Object.assign(names, { "bench.day": day, "bench.talia": bench.talia, "bench.t3": bench.t3, "bench.run": `https://github.com/talialabs/talia/actions/runs/${bench.run}` });
const NUMBERS = ["no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
const number = (n) => NUMBERS[n] ?? String(n);
for (const [where, { machines }] of Object.entries(bench.setups)) {
  const rounds = machines.reduce((all, one) => all + one.rounds, 0);
  names[`bench.${where}.rounds`] = number(rounds);
  names[`bench.${where}.machines`] = machines.length === 1 ? "one machine" : `${number(machines.length)} machines`;
}
// Each round is a dot: a line without a length and with round ends, which stays round however wide the picture is drawn.
const dots = ({ all, middle }) => {
  const most = Math.max(...all.flat()) || 1;
  const at = (n) => +(1 + 98 * n / most).toFixed(1);
  const lane = (app, y) => `<path class="${app ? "u" : "t"}" d="${all[app].map(at).map((x) => `M${x} ${y}h.01`).join("")}"/><path class="${app ? "u" : "t"} m" d="M${at(middle[app])} ${y - 6}v12"/>`;
  return `<svg viewBox="0 0 100 36" preserveAspectRatio="none" aria-hidden="true"><path class="z" d="M1 0v36"/>${lane(1, 10)}${lane(0, 26)}</svg>`;
};
const verdict = (one) => (one.better ? `<b class="${one.better === "talia" ? "u" : "t"}">${one.better}</b>${one.by ? ` ${one.by}` : ""}${one.range ? `<small>${one.range}</small>` : ""}` : one.said);
const lost = ({ failed: [t3, talia] }) => [["talia", talia], ["T3 Code", t3]].filter(([, n]) => n).map(([name, n]) => `<small>${name}: ${number(n)} round${n === 1 ? "" : "s"} failed</small>`).join("");
const head = '<thead><tr><td></td><td></td><th scope="col">talia</th><th scope="col">T3 Code</th><th scope="col">Clearly better</th></tr></thead>';
const count = (rows) => ["talia", "T3 Code", undefined].map((name) => rows.filter(({ better }) => better === name).length);
names["bench.results"] = Object.entries(bench.setups).map(([where, { groups, sizes, left = [], lost: broken = 0 }], i) => {
  const rows = groups.flatMap((group) => group.rows);
  const [talia, t3, none] = count(rows);
  // One mark for each row, those of an app side by side
  const marks = [["u", talia], ["t", t3], ["n", none]].flatMap(([is, n]) => Array(n).fill(is)).map((is, at) => `<path class="${is}" d="M${at * 10 + 3} 0h7l-3 24h-7z"/>`).join("");
  return `<details class="setup"${i ? "" : " open"}><summary><h2>${WHERE[where]}</h2><span class="sum"><svg viewBox="0 0 ${rows.length * 10} 24" preserveAspectRatio="none" aria-hidden="true">${marks}</svg><span><b class="u">talia is better in ${talia}</b> <b class="t">T3 Code in ${t3}</b> <span>no clear winner in ${none}</span></span></span></summary>
<table class="dots"><caption>Size</caption>${head}<tbody>
${sizes.map(([label]) => `<tr><th scope="row">${label}</th><td></td>${cells(measured(where, label))}<td></td></tr>`).join("\n")}
</tbody></table>
${groups.map((group) => (!group.rows.length ? names["bench.scrolling"] : `<table class="dots"><caption>${group.heading}</caption>${head}<tbody>
${group.rows.map((one) => `<tr><th scope="row">${one.label}${lost(one)}</th><td>${dots(one)}</td>${cells(one)}<td>${verdict(one)}</td></tr>`).join("\n")}
</tbody></table>${group.note ? `\n<p class="note">${group.note}</p>` : ""}`)).join("\n")}${left.length ? `\n<p class="note">Not in the tables, because no round of it was right: ${left.map(([label, who]) => `${label} (${who.join(" and ")})`).join("; ")}.</p>` : ""}${broken ? `\n<p class="note">${number(broken)[0].toUpperCase()}${number(broken).slice(1)} more machine${broken === 1 ? "" : "s"} broke down before the end and ${broken === 1 ? "is" : "are"} left out.</p>` : ""}
</details>`;
}).join("\n");
// Where T3 Code is better, whatever the setup, the largest first
const slower = Object.entries(bench.setups).flatMap(([where, { groups }]) => groups.flatMap(({ heading, rows }) => rows.filter(({ better }) => better === "T3 Code").map((one) => ({ where, of: heading.replace(/ \(.*/, ""), ...one })))).sort((a, b) => parseFloat(b.by ?? Infinity) - parseFloat(a.by ?? Infinity) || 0);
names["bench.slower"] = slower.map((one) => `<tr><th scope="row">${one.label}<small>${WHERE[one.where]}: ${one.of}</small></th>${cells(one)}<td>${one.by ?? ""}</td></tr>`).join("\n");
names["bench.machines"] = Object.entries(bench.setups).map(([where, { machines }]) => {
  const each = (key) => [...new Set(machines.map((one) => one[key]))].sort().join(" or ");
  return `<tr><th scope="row">${WHERE[where]}</th><td>${machines.length} machine${machines.length === 1 ? "" : "s"}, ${[...new Set(machines.map(({ chip }) => chip.replaceAll("(R)", "").replace(/ \d+-Core Processor/, "")))].join(" and ")}, ${each("cores")} cores, ${each("memory_gb")} GB, ${each("system")}</td></tr>`;
}).join("\n");
// One recorded step of each app on one line of time: how much of the window still differs from its end
const until = Math.ceil(Math.max(...Object.values(bench.example).map(({ shown }) => shown)) * 1.12 / 100) * 100;
names["bench.until"] = until >= 1000 ? `${until / 1000} s` : `${until} ms`;
names["bench.example"] = ["talia", "T3 Code"].map((name) => {
  const { shown, changed, curve } = bench.example[name];
  const file = `bench-${name.replace(" ", "").toLowerCase()}`;
  const x = (ms) => +(100 * Math.min(ms, until) / until).toFixed(2);
  const highest = Math.max(changed, ...curve.map(([, left]) => left));
  const y = (left) => +(58 - 54 * left / highest).toFixed(1);
  const steps = curve.filter(([ms]) => ms <= until).map(([ms, left], i) => `${i ? `H${x(ms)}V` : `M0 ${y(left)}H${x(ms)}V`}${y(left)}`).join("");
  const image = (when, alt) => `<img src="/app/${file}-${when}.webp" width="640" height="400" loading="lazy" decoding="async" alt="${alt}">`;
  return `<div class="film ${name === "talia" ? "us" : ""}"><h3>${name} <b>${shown} ms</b></h3>
<div>${image("before", `${name}: the page of the thread is still empty`)}${image("shown", `${name}: the messages of the thread are there`)}<span>The last picture before</span><span>The picture that counts</span></div>
<svg viewBox="0 0 100 60" preserveAspectRatio="none" role="img" aria-label="How much of the conversation still changes: it falls under a fifth after ${shown} ms"><path class="z" d="M0 ${y(changed * 0.2)}H100"/><path class="c" d="${steps}H100"/><path class="s" d="M${x(shown)} 0V60"/></svg>
<p class="note"><span>Key pressed</span><span>${names["bench.until"]}</span></p></div>`;
}).join("\n");

add("archivo.woff2");
// Under one name each: the worker puts the newest version's light and dark in their place. The others are close-ups.
mkdirSync(join(out, "app"), { recursive: true });
for (const file of readdirSync(join(src, "app"))) copyFileSync(join(src, "app", file), join(out, "app", file));
// Without the comments and the space at the start of lines. It does not know strings: no /* in one in the style, no line of one
// that begins with // in the script.
const inside = (tag, text, attributes = "") => {
  if (text.includes(`</${tag}`)) throw new Error(`${tag}: ends too early`);
  return { html: `<${tag}${attributes}>${text}</${tag}>`, hash: `'sha256-${createHash("sha256").update(text).digest("base64")}'` };
};
const style = inside("style", fill(read("style.css")).replace(/\/\*[\s\S]*?\*\//g, "").replace(/\n\s*/g, "\n").trim());
const script = inside("script", read("page.js").replace(/^\s*\/\/.*\n/gm, "").replace(/\n\s*/g, "\n").trim());
// The browser may fetch a page of this site when somebody points at its link, before the click. Not the downloads.
const ahead = inside("script", JSON.stringify({ prefetch: [{ where: { and: [{ href_matches: "/*" }, { not: { href_matches: "/download/*" } }] }, eagerness: "moderate" }] }), ' type="speculationrules"');
// Only for the page of the benchmarks
const more = inside("style", read("benchmarks.css").replace(/\/\*[\s\S]*?\*\//g, "").replace(/\n\s*/g, "\n").trim());
Object.assign(names, { style: style.html, script: script.html, ahead: ahead.html, styles: `${style.hash} ${more.hash}`, scripts: `${script.hash} ${ahead.hash}` });
copyFileSync(join(src, "archivo-LICENSE.txt"), join(out, "a/archivo-LICENSE.txt"));

// The shapes, taken from the drawings of the logo
const paths = (file) => [...readFileSync(join(logo, file), "utf8").matchAll(/ d="([^"]+)"/g)].map((m) => m[1]);
const [closed] = paths("mark.svg");
const [, band, iris] = paths("mark-open.svg");
const [letters, dot, japanese] = paths("name-ja.svg");
const lower = closed.lastIndexOf("M");
names.shapes = `<svg class="shapes" aria-hidden="true"><defs>
<path id="u" d="${closed.slice(0, lower)}"/>
<path id="l" d="${closed.slice(lower)}"/>
<g id="b"><path fill="var(--paper)" d="M-5.2 -4.65H7.2V4.65H-5.2Z"/><path d="${band}"/></g>
<path id="i" fill="var(--eye)" fill-rule="evenodd" d="${iris}"/>
<g id="name"><path fill-rule="evenodd" d="${letters}"/><path fill="var(--pink)" d="${dot}"/></g>
<path id="ja" fill="var(--pink)" d="${japanese}"/>
<clipPath id="open"><path d="M-9 -4.65H9V4.65H-9Z"/></clipPath>
</defs></svg>`;

// How many calls of T3 Code's web app talia answers
const { areas, counted } = JSON.parse(readFileSync(join(here, "numbers.json"), "utf8"));
const sum = (at) => areas.reduce((n, area) => n + area[at], 0);
names.answered = String(sum(1));
names.all = String(sum(2));
names.counted = counted;

names.races = fill(races);

// The pages to read: src/pages/<address>.html, three lines about it and then its text, inside of page.html
const pages = ["docs", "claude-code", "codex", "antigravity", "opencode", "kiro", "linux", "t3-code", "benchmarks", "open-source", "about", "privacy", "terms"].map((slug) => {
  const [title, description, name, ...text] = read(`pages/${slug}.html`).split("\n");
  const after = (line, key) => { if (!line.startsWith(`${key}: `)) throw new Error(`${slug}: no ${key}`); return line.slice(key.length + 2); };
  return { slug, title: after(title, "title"), description: after(description, "description"), name: after(name, "name"), text: text.join("\n").trim() };
});
for (const page of pages) {
  const current = (slug) => (slug === page.slug ? ' aria-current="page"' : "");
  names.docs = `<a href="/docs"${current("docs")}>Docs</a>`;
  names.pages = pages.map(({ slug, name }) => `<li><a href="/${slug}"${current(slug)}>${name}</a></li>`).join("\n    ");
  Object.assign(names, page, { text: fill(page.text), style: page.slug === "benchmarks" ? style.html + more.html : style.html });
  writeFileSync(join(out, `${page.slug}.html`), fill(read("page.html")));
}
names.style = style.html;
names.pages = pages.map(({ slug, name }) => `<li><a href="/${slug}">${name}</a></li>`).join("\n    ");
names.addresses = ["", ...pages.map(({ slug }) => slug)].map((slug) => `  <url><loc>https://talialabs.dev/${slug}</loc></url>`).join("\n");
writeFileSync(join(out, "sitemap.xml"), fill(read("sitemap.xml")));
for (const page of ["index.html", "404.html"]) writeFileSync(join(out, page), fill(read(page)));
copyFileSync(join(logo, "icon-small.svg"), join(out, "favicon.svg"));
copyFileSync(join(logo, "icon-open-small.svg"), join(out, "favicon-open.svg"));
writeFileSync(join(out, "_headers"), fill(read("_headers")));
copyFileSync(join(src, "robots.txt"), join(out, "robots.txt"));
console.log(`site/public: ${names.answered} of ${names.all}`);

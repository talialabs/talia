// What /status.json says: how far talia is and when it may be done (in the cut), the calls that are answered (the wall),
// what is counted, and what can be downloaded. Whatever is missing or odd there leaves its part of the page as drawn.
(() => {
  const root = document.documentElement;
  const minute = 60e3;
  const old = 6 * 60 * minute;
  const releases = "https://github.com/talialabs/talia/releases/";
  let last = null;

  const number = (n) => typeof n === "number" && Number.isFinite(n) && n >= 0;
  const text = (t) => typeof t === "string" && t.trim() !== "";
  const list = (l, fits) => (Array.isArray(l) ? l.filter((one) => one && fits(one)) : []);
  const words = ["none", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
  const make = (tag, name, ...inside) => {
    const el = document.createElement(tag);
    if (name) el.className = name;
    el.append(...inside);
    return el;
  };
  const link = (url, name, ...inside) => {
    const a = make("a", name, ...inside);
    a.href = url;
    return a;
  };
  const put = (selector, words) => {
    for (const el of document.querySelectorAll(selector)) if (el.textContent !== words) el.textContent = words;
  };
  // Draws again only when there is something new to draw.
  const drawn = {};
  const news = (what, value) => {
    const now = JSON.stringify(value);
    if (drawn[what] === now) return false;
    drawn[what] = now;
    return true;
  };

  const when = (date, now) => {
    const day = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate(), 12);
    const days = Math.round((day(date) - day(now)) / (24 * 60 * minute));
    if (days > 6) return `about ${date.toLocaleDateString("en-GB", { day: "numeric", month: "long" })}`; // the hour would be made up
    const name = days === 0 ? "today" : days === 1 ? "tomorrow" : date.toLocaleDateString("en-GB", { weekday: "long" });
    return `${name}, about ${date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;
  };
  const ago = (ms) => {
    const minutes = Math.max(0, Math.floor(ms / minute));
    if (minutes < 1) return "just now";
    if (minutes < 60) return `${minutes} minute${minutes === 1 ? "" : "s"} ago`;
    const hours = Math.floor(minutes / 60);
    return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  };

  // The number in the cut, with one guess, or with one for the server and one for the app
  const showCount = (now) => {
    const groups = list(last?.groups, (g) => text(g.name) && number(g.done) && number(g.all) && g.all > 0 && number(g.percent)).slice(0, 2);
    const apart = groups.length === 2;
    const over = (g) => g.done >= g.all;
    const whole = apart && groups.every(over);
    const age = last ? now - Date.parse(last.updated) : NaN;
    const good = age < old && number(last.percent) && (last.percent < 100 || whole);
    root.classList.toggle("counted", good);
    root.classList.toggle("apart", good && apart);
    root.classList.toggle("whole", good && whole);
    if (!good) return false;

    put(".percent", `${whole ? 100 : Math.min(99, Math.floor(last.percent))}%`);
    const later = (eta) => { const date = new Date(eta ?? NaN); return date > now ? date : null; };
    let known;
    if (apart) {
      const lines = groups.map((g) => {
        const eta = over(g) ? null : later(g.eta);
        known ||= Boolean(eta);
        return [g.name.replace(/ version$/, ""), `${over(g) ? 100 : Math.min(99, Math.floor(g.percent))}%`, over(g) ? "done" : eta ? `done ${when(eta, now)}` : "no guess right now"];
      });
      if (news("groups", lines)) {
        for (const el of document.querySelectorAll(".groups")) {
          el.replaceChildren(...lines.map(([name, much, done]) => make("div", "group", make("b", "name-of", name), " ", make("span", "much", much), " ", make("span", "done", done), " ")));
        }
      }
    } else {
      const eta = later(last.eta);
      known = Boolean(eta);
      put(".eta", eta ? `Done ${when(eta, now)}` : "Done when? No guess right now");
    }
    const hours = number(last.paceHours) && last.paceHours > 1 ? `${last.paceHours} hours` : "hour";
    put(".basis", known ? `Guessed from the last ${hours},` : "");
    put(".age", `${known ? "counted" : "Counted"} ${ago(age)}`);
    return true;
  };

  // The wall: as many marks awake as there are calls answered. This stays true however old the count is, with its date.
  const showWall = () => {
    const calls = list(last?.parts, (p) => p.name === "Calls of the web app" && Number.isInteger(p.done) && Number.isInteger(p.all))[0];
    const wall = document.getElementById("wall");
    const marks = [...wall.querySelectorAll("svg")];
    if (!calls || calls.done > calls.all || calls.all > marks.length) return;
    if (!news("wall", [calls.done, calls.all, new Date(last.updated).toDateString()])) return;
    const shut = marks.filter((m) => m.classList.contains("shut"));
    const more = calls.done - (marks.length - shut.length);
    if (more > 0) for (const m of shut.slice(0, more)) m.classList.remove("shut");
    if (more < 0) for (const m of marks.filter((m) => !m.classList.contains("shut")).slice(more)) m.classList.add("shut");
    if (more) dispatchEvent(new Event("wall"));

    const away = marks.length - calls.done;
    const out = marks.length - calls.all;
    const say = (n) => words[n] ?? String(n);
    const Say = (n) => say(n)[0].toUpperCase() + say(n).slice(1);
    put(".awake", String(calls.done));
    put("#others", away === 0 ? "" : `The other ${say(away)} ${away === 1 ? "is" : "are"} ${away === out ? "left out on purpose" : "asleep"}.`);
    put("#left-out", out === 0 ? "" : `${Say(out)} of the ${marks.length} calls ${out === 1 ? "is" : "are"} left out on purpose.`);
    put("#counted", new Date(last.updated).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric" }));
  };

  const showParts = (good) => {
    const section = document.getElementById("parts");
    const parts = good ? list(last.parts, (p) => text(p.name) && number(p.done) && number(p.all)) : [];
    if (!parts.length) { section.hidden = true; return; }
    // It comes in only where nobody is looking, so that nothing jumps.
    if (section.hidden && section.nextElementSibling.getBoundingClientRect().top < innerHeight + 100) return;
    section.hidden = false;
    if (!news("parts", parts)) return;
    section.querySelector("tbody").replaceChildren(...parts.map((p) => {
      const name = make("th", "", p.name);
      name.scope = "row";
      return make("tr", "", name, make("td", "", make("b", "", String(p.done)), ` of ${p.all}`));
    }));
  };

  // Downloads: first the one for the visitor's system. Nothing starts by itself.
  const systems = { mac: /\bmac|darwin/i, windows: /\bwindows\b/i, linux: /\blinux\b/i };
  const system = () => {
    const platform = navigator.userAgentData?.platform || navigator.platform || "";
    if (/android/i.test(navigator.userAgent) || (/^mac/i.test(platform) && navigator.maxTouchPoints > 1)) return null;
    return /^mac/i.test(platform) ? systems.mac : /^win/i.test(platform) ? systems.windows : /^linux/i.test(platform) ? systems.linux : null;
  };
  const ours = (url) => {
    try { return text(url) && url.startsWith(releases) && new URL(url).href.startsWith(releases); } catch { return false; }
  };
  // An entry says itself whether it is the app or the server; without that, its name decides.
  const kind = (d) => (d.kind === "app" || d.kind === "server" ? d.kind : /\bapp\b/i.test(d.name) ? "app" : "server");
  const plain = (name) => name.replace(/\s*\b(desktop app|app|server)\b/i, "").replace(/^[\s,]+/, "") || name;
  const showDownloads = () => {
    const all = list(last?.downloads, (d) => text(d.name) && ours(d.url));
    if (!news("downloads", all)) return;
    root.classList.toggle("released", all.length > 0);
    put(".state", all.length ? "First version. Expect rough edges." : "In development, not released yet.");
    const apps = all.filter((d) => kind(d) === "app");
    const servers = all.filter((d) => kind(d) === "server");
    put("#native", apps.length ? "The native desktop app." : "A native desktop app is on the way.");
    const get = document.querySelector(".get");
    const more = document.querySelector(".more");
    get.replaceChildren();
    more.replaceChildren();
    if (!all.length) return;

    // The visitor's system counts most, then the app before the server, then the processor.
    const mine = system();
    const arm = /aarch64|arm/i.test(navigator.platform || "");
    const fit = (d) => (mine?.test(d.name) ? 4 : 0) + (kind(d) === "app" ? 2 : 0) + (mine && (mine === systems.mac || arm) === /arm|aarch|apple/i.test(d.name) ? 1 : 0);
    const first = [...all].sort((a, b) => fit(b) - fit(a))[0];
    const facts = (d) => [text(d.version) && d.version, number(d.size) && d.size > 0 && `${Math.max(1, Math.round(d.size / 1e6))} MB`].filter(Boolean);
    const [head, ...rest] = plain(first.name).split(",").map((part) => part.trim());
    const label = kind(first) === "app" ? `Download the ${head} app` : apps.length ? `Download the ${head} server` : `Download for ${head}`;
    get.append(
      link(first.url, "go", label, make("small", "", [...rest, ...facts(first)].join(", "))),
      link("https://github.com/talialabs/talia", "go second", make("span", "long", "Read the source"), make("span", "short", "Source")),
    );
    const line = (title, entries) => {
      const others = entries.filter((d) => d !== first);
      if (!others.length) return;
      const p = make("p", "", make("b", "", title), " ");
      others.forEach((d, i) => {
        const small = facts(d).join(", ");
        p.append(i ? "; " : "", link(d.url, "", plain(d.name)), small ? make("span", "facts", ` (${small})`) : "");
      });
      more.append(p);
    };
    const both = apps.length > 0 && servers.length > 0;
    line(both && apps.includes(first) ? "App also for" : both ? "App for" : "Also for", apps);
    line(both && servers.includes(first) ? "Server also for" : both ? "Server for" : "Also for", servers);
    if (apps.some((d) => systems.mac.test(d.name) && d.signed !== true)) {
      more.append(make("p", "mac", "The Mac app isn’t signed yet: move it to Applications, then run ", make("code", "", "xattr -dr com.apple.quarantine /Applications/talia.app")));
    }
  };

  const show = () => {
    const good = showCount(new Date());
    showWall();
    showParts(good);
    showDownloads();
  };
  const ask = async () => {
    if (document.hidden) return;
    try {
      const answer = await fetch("/status.json", { cache: "no-store", signal: AbortSignal.timeout(20e3) });
      const status = answer.ok ? await answer.json() : null;
      if (status?.v === 1 && Number.isFinite(Date.parse(status.updated))) last = status;
    } catch { /* the last count stays, with its age */ }
    show();
  };
  document.addEventListener("DOMContentLoaded", () => {
    ask();
    setInterval(ask, minute);
    document.addEventListener("visibilitychange", ask);
  });
})();

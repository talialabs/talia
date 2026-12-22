// How far talia is, from /status.json: the number in the cut, when it may be done, and what is counted.
// Anything missing, odd, older than six hours or finished leaves the page as it is without this file.
(() => {
  const minute = 60e3;
  const old = 6 * 60 * minute;
  let last = null;

  const number = (n) => typeof n === "number" && Number.isFinite(n) && n >= 0;
  const usable = (s) => s && s.v === 1 && number(s.percent) && s.percent < 100 && Number.isFinite(Date.parse(s.updated));

  const when = (date, now) => {
    const day = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate(), 12);
    const days = Math.round((day(date) - day(now)) / (24 * 60 * minute));
    const name = days === 0 ? "today"
      : days === 1 ? "tomorrow"
      : days < 7 ? `on ${date.toLocaleDateString("en", { weekday: "long" })}`
      : `on ${date.toLocaleDateString("en-GB", { day: "numeric", month: "long" })}`;
    return `${name}, about ${date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;
  };
  const ago = (ms) => {
    const minutes = Math.max(0, Math.floor(ms / minute));
    if (minutes < 1) return "just now";
    if (minutes < 60) return `${minutes} minute${minutes === 1 ? "" : "s"} ago`;
    const hours = Math.floor(minutes / 60);
    return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  };
  const put = (selector, text) => {
    for (const el of document.querySelectorAll(selector)) if (el.textContent !== text) el.textContent = text;
  };

  const showParts = () => {
    const section = document.getElementById("parts");
    const parts = Array.isArray(last.parts) ? last.parts.filter((p) => p && typeof p.name === "string" && number(p.done) && number(p.all)) : [];
    if (!parts.length) { section.hidden = true; return; }
    if (section.hidden) {
      // It comes in only where nobody is looking, so that nothing jumps.
      const next = section.nextElementSibling.getBoundingClientRect().top;
      if (next < innerHeight + 100) return;
    }
    section.querySelector("tbody").replaceChildren(...parts.map((p) => {
      const row = document.createElement("tr");
      const name = document.createElement("th");
      name.scope = "row";
      name.textContent = p.name;
      const count = document.createElement("td");
      const done = document.createElement("b");
      done.textContent = p.done;
      count.append(done, ` of ${p.all}`);
      row.append(name, count);
      return row;
    }));
    section.hidden = false;
  };

  const show = () => {
    const now = new Date();
    const age = last ? now - Date.parse(last.updated) : Infinity;
    const good = age < old;
    document.documentElement.classList.toggle("counted", good);
    if (!good) { document.getElementById("parts").hidden = true; return; }
    put(".percent", `${Math.floor(last.percent)}%`);
    const eta = new Date(last.eta ?? NaN);
    const known = eta > now;
    put(".eta", known ? `Done ${when(eta, now)}` : "Done when? No guess right now");
    const hours = number(last.paceHours) && last.paceHours > 1 ? `${last.paceHours} hours` : "hour";
    put(".basis", known ? `Guessed from the last ${hours},` : "");
    put(".age", `${known ? "counted" : "Counted"} ${ago(age)}`);
    showParts();
  };

  const ask = async () => {
    if (document.hidden) return;
    try {
      const answer = await fetch("/status.json", { cache: "no-store", signal: AbortSignal.timeout(20e3) });
      const status = answer.ok ? await answer.json() : null;
      if (status && status.v === 1) last = usable(status) ? status : null;
    } catch { /* the last count stays until it is too old */ }
    show();
  };
  document.addEventListener("DOMContentLoaded", () => {
    ask();
    setInterval(ask, minute);
    document.addEventListener("visibilitychange", ask);
  });
})();

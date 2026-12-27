// Three things: the cut opens as you scroll, the eye looks at the pointer, and the tab's icon sleeps when the tab does.
// Nothing here runs on a clock; every frame drawn here answers a scroll, a pointer or a key.
(() => {
  const root = document.documentElement;
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  const setCalm = () => root.classList.toggle("moves", !calm.matches);
  setCalm();
  if (!calm.matches) root.classList.add("closed", "opening");
  // What is further down is laid out once somebody does something (style.css). Not for who comes back, reloads or wants a part of the
  // page: the browser has to find that place.
  const came = performance.getEntriesByType("navigation")[0];
  if (came?.type === "navigate" && !location.hash && !came.name.includes("#")) root.classList.add("fresh");

  document.addEventListener("DOMContentLoaded", () => {
    const cut = document.getElementById("cut");
    const stage = cut.querySelector(".stage");
    const bolt = document.getElementById("bolt");
    const clamp = (n) => Math.min(1, Math.max(0, n));
    const inOut = (n) => n * n * (3 - 2 * n);

    // The cut. Where the scroll can drive it (style.css), nothing is done here.
    const itself = CSS.supports("animation-timeline", "scroll()");
    const slides = stage.querySelectorAll(".paper, .half, .top, .words, .tell, .bolt, figure");
    let room = 1;
    const measure = () => { room = Math.max(1, cut.offsetHeight - stage.offsetHeight); };
    const part = () => {
      if (itself) return;
      const p = clamp(scrollY / room / .82);
      const out = (clamp(p / .42) ** 2).toFixed(4), s = inOut(clamp((p - .06) / .94)).toFixed(4);
      for (const { style } of slides) { style.setProperty("--out", out); style.setProperty("--s", s); }
    };

    // The eye. Its place is measured once and kept, so looking around needs no layout.
    let big;
    let at = null; // where the pointer is, in the window
    const place = () => {
      const bolted = bolt.getBoundingClientRect();
      const [right, down = 0] = (getComputedStyle(bolt).translate ?? "").split(" ").map((n) => parseFloat(n) || 0); // by the scroll, as is the top of the stage
      big = { x: bolted.left - right + bolted.width * .65, y: bolted.top - down - stage.getBoundingClientRect().top + bolted.height * .45, size: bolted.width };
    };
    // How far the iris goes along the cut and across it, in units of the drawing, to look from an eye at a point
    const cos = .8944, sin = -.4472;
    const toward = (eye, x, y, reach) => {
      const dx = x - eye.x, dy = y - eye.y;
      const far = Math.hypot(dx, dy) || 1;
      const much = reach * Math.min(1, far / eye.size) / far;
      return [(dx * cos + dy * sin) * much, (dy * cos - dx * sin) * much];
    };
    const see = () => {
      if (!big) return; // an event came before the first measuring
      const x = at ? at.x : innerWidth / 2;
      const y = at ? at.y : innerHeight / 2;
      if (scrollY < room * .5) {
        const [along, across] = at ? toward(big, x, y, 1.9) : toward(big, big.x - 300, big.y + 200 + scrollY, 1.6);
        bolt.querySelector(".iris").setAttribute("transform", `translate(${along.toFixed(2)} ${(across * .9).toFixed(2)})`);
      }
    };

    let asked = 0;
    let moved = false;
    const frame = () => {
      asked = 0;
      if (moved && !calm.matches) part();
      moved = false;
      see();
    };
    const ask = () => { asked ||= requestAnimationFrame(frame); };

    const blink = (el, ms = 130) => {
      if (calm.matches) return;
      el.classList.add("blink");
      setTimeout(() => { el.classList.remove("blink"); setTimeout(ask, 300); }, ms);
    };

    // Once there is a pointer to look at, the eye has nothing to do before the scroll ends.
    addEventListener("scroll", () => { if (itself && at) return; moved = true; ask(); }, { passive: true });
    addEventListener("scrollend", ask);
    addEventListener("pointermove", (e) => { at = { x: e.clientX, y: e.clientY }; ask(); }, { passive: true });
    addEventListener("pointerdown", (e) => {
      at = { x: e.clientX, y: e.clientY };
      ask();
      blink(bolt);
    }, { passive: true });
    // With the keyboard, the eye looks at what has the focus.
    document.addEventListener("focusin", (e) => {
      if (!e.target.matches(":focus-visible")) return;
      if (e.target.closest(".scene") && scrollY > 0) scrollTo({ top: 0, behavior: "instant" });
      const box = e.target.getBoundingClientRect();
      at = { x: box.left + box.width / 2, y: box.top + box.height / 2 };
      ask();
    });

    const all = () => { measure(); if (!calm.matches) part(); place(); see(); };
    new ResizeObserver(all).observe(document.body);
    calm.addEventListener("change", () => { setCalm(); root.classList.remove("closed"); all(); });

    // At the first sign of somebody, one section at a time whenever the browser has nothing else to do. All at once for a
    // key or a click, which may lead anywhere in the page.
    const later = root.classList.contains("fresh") ? [...document.querySelectorAll(".agents, .show, .fast, .get, footer")] : [];
    const idle = window.requestIdleCallback ?? setTimeout;
    const one = () => { if (later.length) { later.shift().style.contentVisibility = "visible"; idle(one); } };
    for (const sign of ["pointermove", "touchstart", "scroll"]) addEventListener(sign, () => idle(one), { once: true, passive: true });
    for (const sign of ["keydown", "click"]) addEventListener(sign, () => { while (later.length) later.shift().style.contentVisibility = "visible"; }, { once: true, capture: true });

    // The tab
    const icon = document.getElementById("favicon");
    const tab = () => { icon.href = document.hidden ? "/favicon.svg" : "/favicon-open.svg"; };
    document.addEventListener("visibilitychange", tab);
    setTimeout(() => {
      root.classList.remove("closed");
      tab();
      // Only the opening is slow; a window that changes its size is followed at once.
      setTimeout(() => root.classList.remove("opening"), 850);
    }, calm.matches ? 0 : 450);
  });
})();

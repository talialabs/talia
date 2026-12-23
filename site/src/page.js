// Three things: the cut opens as you scroll, the eyes look at the pointer, and the tab's icon sleeps when the tab does.
// Nothing here runs on a clock; every frame drawn here answers a scroll, a pointer or a key.
(() => {
  const root = document.documentElement;
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  const setCalm = () => root.classList.toggle("moves", !calm.matches);
  setCalm();
  if (!calm.matches) root.classList.add("closed");

  document.addEventListener("DOMContentLoaded", () => {
    const cut = document.getElementById("cut");
    const stage = cut.querySelector(".stage");
    const bolt = document.getElementById("bolt");
    const wall = document.getElementById("wall");
    const clamp = (n) => Math.min(1, Math.max(0, n));
    const inOut = (n) => n * n * (3 - 2 * n);

    // The cut
    let room = 1;
    const measure = () => { room = Math.max(1, cut.offsetHeight - stage.offsetHeight); };
    const part = () => {
      const p = clamp(scrollY / room / .82);
      stage.style.setProperty("--out", (clamp(p / .42) ** 2).toFixed(4));
      stage.style.setProperty("--s", inOut(clamp((p - .06) / .94)).toFixed(4));
    };

    // The eyes. Places are measured once and kept, so looking around needs no layout.
    // The big iris is moved in its drawing; the small ones are drawn on one canvas over the wall, because moving
    // hundreds of drawings costs a slow frame each time.
    const canvas = document.createElement("canvas");
    const pen = canvas.getContext("2d");
    const dark = matchMedia("(prefers-color-scheme: dark)");
    let eyes = [];
    let big;
    let frameOfWall;
    let at = null; // where the pointer is, in the window
    const place = () => {
      const box = wall.getBoundingClientRect();
      frameOfWall = { x: box.left, y: box.top + scrollY, w: box.width, h: box.height };
      eyes = [...wall.querySelectorAll("svg:not(.shut)")].map((svg) => {
        const own = svg.getBoundingClientRect();
        return { svg, x: own.left - box.left + own.width * .6406, y: own.top - box.top + own.height * .4412, size: own.width };
      });
      const sharp = Math.min(2, devicePixelRatio);
      canvas.width = Math.round(box.width * sharp);
      canvas.height = Math.round(box.height * sharp);
      const bolted = bolt.getBoundingClientRect();
      big = { x: bolted.left + bolted.width * .65, y: bolted.top + bolted.height * .45, size: bolted.width };
    };
    // How far the iris goes along the cut and across it, in units of the drawing, to look from an eye at a point
    const cos = .8944, sin = -.4472;
    const toward = (eye, x, y, reach) => {
      const dx = x - eye.x, dy = y - eye.y;
      const far = Math.hypot(dx, dy) || 1;
      const much = reach * Math.min(1, far / eye.size) / far;
      return [(dx * cos + dy * sin) * much, (dy * cos - dx * sin) * much];
    };
    let wallSeen = false;
    let live = false; // the canvas has taken over from the drawings
    const see = () => {
      const x = at ? at.x : innerWidth / 2;
      const y = at ? at.y : innerHeight / 2;
      if (scrollY < room * .5) {
        const [along, across] = at ? toward(big, x, y, 1.9) : toward(big, big.x - 300, big.y + 200 + scrollY, 1.6);
        bolt.querySelector(".iris").setAttribute("transform", `translate(${along.toFixed(2)} ${(across * .9).toFixed(2)})`);
      }
      if (!wallSeen || !live) return;
      const style = getComputedStyle(root);
      const wx = x - frameOfWall.x, wy = y + scrollY - frameOfWall.y;
      pen.setTransform(canvas.width / frameOfWall.w, 0, 0, canvas.height / frameOfWall.h, 0, 0);
      pen.clearRect(0, 0, frameOfWall.w, frameOfWall.h);
      const dots = (radius, colour) => {
        pen.fillStyle = colour;
        pen.beginPath();
        for (const eye of eyes) {
          if (eye.svg.classList.contains("blink")) continue;
          const unit = eye.size / 72;
          const along = toward(eye, wx, wy, 1.9)[0] * unit;
          const cx = eye.x + along * cos, cy = eye.y + along * sin;
          pen.moveTo(cx + radius * unit, cy);
          pen.arc(cx, cy, radius * unit, 0, 7);
        }
        pen.fill();
      };
      dots(4, style.getPropertyValue("--eye"));
      dots(1.67, style.getPropertyValue("--paper"));
    };
    const goLive = () => {
      live = true;
      wall.append(canvas);
      wall.classList.add("live");
      ask();
    };
    dark.addEventListener("change", () => ask());

    // The live count woke some of the wall, or put some to sleep. The canvas follows when their lids have moved.
    addEventListener("wall", () => setTimeout(() => { place(); ask(); }, 400));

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

    addEventListener("scroll", () => { moved = true; ask(); }, { passive: true });
    addEventListener("pointermove", (e) => { at = { x: e.clientX, y: e.clientY }; ask(); }, { passive: true });
    addEventListener("pointerdown", (e) => {
      at = { x: e.clientX, y: e.clientY };
      ask();
      blink(bolt);
      const one = e.target.closest?.(".wall svg");
      if (one) blink(one, 900);
    }, { passive: true });
    // With the keyboard, the eye looks at what has the focus.
    document.addEventListener("focusin", (e) => {
      if (!e.target.matches(":focus-visible")) return;
      if (e.target.closest(".scene") && scrollY > 0) scrollTo({ top: 0, behavior: "instant" });
      const box = e.target.getBoundingClientRect();
      at = { x: box.left + box.width / 2, y: box.top + box.height / 2 };
      ask();
    });

    const all = () => { measure(); if (calm.matches) { stage.style.removeProperty("--s"); stage.style.removeProperty("--out"); } else part(); place(); see(); };
    new ResizeObserver(all).observe(document.body);
    calm.addEventListener("change", () => { setCalm(); root.classList.remove("closed", "asleep"); all(); });

    // The small ones wake in a wave that runs across the cut.
    if (!calm.matches) root.classList.add("asleep");
    new IntersectionObserver(([entry], watcher) => {
      wallSeen = entry.isIntersecting;
      if (!wallSeen) return;
      if (root.classList.contains("asleep")) {
        const top = wall.getBoundingClientRect().top + scrollY;
        const wide = innerWidth;
        for (const svg of wall.children) {
          const box = svg.getBoundingClientRect();
          svg.style.transitionDelay = `${Math.round((box.left + 2 * (box.top + scrollY - top)) / wide * 550)}ms`;
        }
        root.classList.remove("asleep");
        setTimeout(() => { for (const svg of wall.children) svg.style.transitionDelay = ""; goLive(); }, 2300);
      } else if (!live && calm.matches) goLive();
      ask();
    }, { rootMargin: "0px 0px -18% 0px" }).observe(wall);

    // The tab
    const icon = document.getElementById("favicon");
    const tab = () => { icon.href = document.hidden ? "/favicon.svg" : "/favicon-open.svg"; };
    document.addEventListener("visibilitychange", tab);
    setTimeout(() => { root.classList.remove("closed"); tab(); }, calm.matches ? 0 : 450);
  });
})();

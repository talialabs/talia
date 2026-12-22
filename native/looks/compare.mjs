// What differs between the web app's picture and the native one: the texts, pair by pair; the pixels
// outside all text; and the boxes both have.

/** A difference of a channel up to this is a soft edge or a shadow. */
const TOLERANCE = 6;
/** Padding, in points, around a text's rectangle before it is covered. */
const COVER_PAD = 1.5;
/** A side of the cells in which differing pixels are gathered into areas, in points. */
const CELL = 8;
/** Where the sidebar ends, in points: texts left of it are paired among themselves first. */
const SIDEBAR = 190;

const key = (text) => text.normalize("NFKC").replace(/\s+/g, " ").trim();
const isMark = (text) => /^[•·‣◦○●]*$/.test(key(text));
const centre = ([x, y, w, h]) => [x + w / 2, y + h / 2];
const distance = (a, b) => Math.hypot(centre(a.rect)[0] - centre(b.rect)[0], centre(a.rect)[1] - centre(b.rect)[1]);
const overlap = (a, b) => Math.max(0, Math.min(a[0] + a[2], b[0] + b[2]) - Math.max(a[0], b[0])) * Math.max(0, Math.min(a[1] + a[3], b[1] + b[3]) - Math.max(a[1], b[1]));
const area = ([, , w, h]) => w * h;
const round = (value) => Math.round(value * 10) / 10;

/** A colour as it shows on `under`, as [r, g, b]. */
const shown = ([r, g, b, a], under) => [r, g, b].map((c, i) => Math.round(c * a + under[i] * (1 - a)));
const apart = (a, b) => Math.max(Math.abs(a[0] - b[0]), Math.abs(a[1] - b[1]), Math.abs(a[2] - b[2]));
export const hex = (rgb) => `#${rgb.slice(0, 3).map((c) => c.toString(16).padStart(2, "0")).join("")}${rgb.length > 3 && rgb[3] < 1 ? Math.round(rgb[3] * 255).toString(16).padStart(2, "0") : ""}`;

/**
 * Pairs two lists of one and the same words in their reading order: as many as the shorter list
 * has, and among the ways to do that the one that keeps them nearest.
 */
function inOrder(web, app) {
  const swapped = web.length > app.length;
  const [few, many] = swapped ? [app, web] : [web, app];
  // cost[i][j]: the least total distance of the first i of `few` among the first j of `many`.
  const cost = [Array(many.length + 1).fill(0)];
  for (let i = 1; i <= few.length; i += 1) {
    cost.push(Array(many.length + 1).fill(Infinity));
    for (let j = i; j <= many.length; j += 1) cost[i][j] = Math.min(cost[i][j - 1], cost[i - 1][j - 1] + distance(few[i - 1], many[j - 1]));
  }
  const pairs = [];
  for (let i = few.length, j = many.length; i > 0; j -= 1) {
    if (cost[i][j] === cost[i][j - 1]) continue;
    pairs.push(swapped ? [many[j - 1], few[i - 1]] : [few[i - 1], many[j - 1]]);
    i -= 1;
  }
  return pairs;
}

/** Pairs the two sides' texts by their words and order, then by their place. */
export function compareTexts(webTexts, appTexts, dark) {
  const under = dark ? [22, 22, 22] : [245, 245, 245];
  const web = webTexts.filter((t) => !isMark(t.text));
  const app = appTexts.filter((t) => !isMark(t.text));
  const taken = new Set();
  const pairs = [];
  const same = (region) => {
    const groups = new Map();
    [web, app].forEach((list, side) => {
      for (const text of list) {
        if (taken.has(text)) continue;
        const name = `${region(text)}\n${key(text.text)}`;
        if (!groups.has(name)) groups.set(name, [[], []]);
        groups.get(name)[side].push(text);
      }
    });
    for (const [webs, apps] of groups.values()) {
      for (const [w, a] of inOrder(webs, apps)) {
        taken.add(w).add(a);
        pairs.push({ web: w, app: a, how: "same" });
      }
    }
  };
  const pass = (allowed, how) => {
    const candidates = [];
    for (const w of web) {
      if (taken.has(w)) continue;
      for (const a of app) if (!taken.has(a) && allowed(w, a)) candidates.push([distance(w, a), w, a]);
    }
    candidates.sort((x, y) => x[0] - y[0]);
    for (const [, w, a] of candidates) {
      if (taken.has(w) || taken.has(a)) continue;
      taken.add(w).add(a);
      pairs.push({ web: w, app: a, how });
    }
  };
  same((text) => (centre(text.rect)[0] < SIDEBAR ? "sidebar" : "rest"));
  // The same words that moved across.
  same(() => "");
  // A shortened or lengthened text near where it was.
  pass((w, a) => {
    const [x, y] = [key(w.text).toLowerCase(), key(a.text).toLowerCase()];
    const short = x.length < y.length ? x : y;
    const long = x.length < y.length ? y : x;
    return short.length >= 3 && long.includes(short) && distance(w, a) < 80;
  }, "part");
  // Other words in the same place.
  const long = (text) => key(text.text).length >= 4;
  pass((w, a) => distance(w, a) < 6 || (long(w) && long(a) && Math.abs(a.rect[0] - w.rect[0]) < 24 && Math.abs(a.baseline - w.baseline) < 12), "place");

  for (const pair of pairs) {
    const { web: w, app: a } = pair;
    pair.dx = round(a.rect[0] - w.rect[0]);
    pair.dy = round(a.baseline - w.baseline);
    pair.dw = round(a.rect[2] - w.rect[2]);
    pair.dsize = round(a.size - w.size);
    pair.dweight = a.weight - w.weight;
    const unknown = a.placeholder || w.mixed;
    pair.colours = unknown ? [shown(w.color, under), shown(w.color, under)] : [shown(w.color, under), shown(a.color, under)];
    pair.dcolour = apart(...pair.colours);
    pair.off = [pair.dx, pair.dy, pair.dw, pair.dsize].some((d) => Math.abs(d) > 1);
  }
  // Where an offset first shows: below it everything carries it.
  const regions = new Map();
  for (const pair of [...pairs].sort((p, q) => p.web.baseline - q.web.baseline)) {
    const region = pair.web.where.split(" ").slice(0, 2).join(" ");
    const before = regions.get(region);
    pair.dstep = round(before === undefined ? pair.dy : pair.dy - before);
    regions.set(region, pair.dy);
  }
  const alone = (side, list) => list.filter((t) => !taken.has(t)).map((t) => ({ side, ...t }));
  return { pairs, only: [...alone("web", web), ...alone("app", app)], under };
}

/** Covers the rectangles in one colour. */
function cover(picture, rects, colour) {
  const { width, height, data } = picture;
  const mask = new Uint8Array(width * height);
  const scale = 2;
  for (const [x, y, w, h] of rects) {
    const x1 = Math.max(0, Math.floor((x - COVER_PAD) * scale));
    const x2 = Math.min(width, Math.ceil((x + w + COVER_PAD) * scale));
    const y1 = Math.max(0, Math.floor((y - COVER_PAD) * scale));
    const y2 = Math.min(height, Math.ceil((y + h + COVER_PAD) * scale));
    for (let row = y1; row < y2; row += 1) mask.fill(1, row * width + x1, row * width + Math.max(x1, x2));
  }
  const covered = Buffer.from(data);
  for (let p = 0; p < mask.length; p += 1) if (mask[p]) covered.set(colour, p * 4);
  return { mask, covered: { width, height, data: covered } };
}

/**
 * The share of pixels outside all text that differ, a picture of which, and the areas they gather
 * in. A pixel matches when the other picture has one close to it within a pixel.
 */
export function comparePixels(web, app, rects) {
  if (web.width !== app.width || web.height !== app.height) throw new Error(`sizes differ: ${web.width}x${web.height} and ${app.width}x${app.height}`);
  const { width, height } = web;
  const flat = [128, 90, 200, 255];
  const { mask, covered: coveredWeb } = cover(web, rects, flat);
  const { covered: coveredApp } = cover(app, rects, flat);
  const a = coveredWeb.data;
  const b = coveredApp.data;
  const near = (from, p, x, y, in_) => {
    for (let dy = -1; dy <= 1; dy += 1) {
      const row = y + dy;
      if (row < 0 || row >= height) continue;
      for (let dx = -1; dx <= 1; dx += 1) {
        const column = x + dx;
        if (column < 0 || column >= width) continue;
        const q = (row * width + column) * 4;
        if (Math.abs(from[p] - in_[q]) <= TOLERANCE && Math.abs(from[p + 1] - in_[q + 1]) <= TOLERANCE && Math.abs(from[p + 2] - in_[q + 2]) <= TOLERANCE) return true;
      }
    }
    return false;
  };
  const diff = new Uint8Array(width * height);
  let differing = 0;
  let outside = 0;
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const i = y * width + x;
      if (mask[i]) continue;
      outside += 1;
      const p = i * 4;
      if (a[p] === b[p] && a[p + 1] === b[p + 1] && a[p + 2] === b[p + 2]) continue;
      if (near(a, p, x, y, b) && near(b, p, x, y, a)) continue;
      diff[i] = 1;
      differing += 1;
    }
  }

  // The picture of the difference: the web's, faded, with red where the two differ.
  const data = Buffer.from(web.data);
  for (let i = 0; i < width * height; i += 1) {
    const p = i * 4;
    if (diff[i]) data.set([230, 0, 60, 255], p);
    else if (mask[i]) data.set([190, 180, 215, 255], p);
    else for (let c = 0; c < 3; c += 1) data[p + c] = 255 - ((255 - data[p + c]) >> 2);
  }

  const size = CELL * 2;
  const columns = Math.ceil(width / size);
  const rows = Math.ceil(height / size);
  const counts = new Uint32Array(columns * rows);
  for (let i = 0; i < diff.length; i += 1) if (diff[i]) counts[Math.floor(Math.floor(i / width) / size) * columns + Math.floor((i % width) / size)] += 1;
  const marked = [...counts].map((n) => n > size * size * 0.04);
  const areas = [];
  for (let start = 0; start < marked.length; start += 1) {
    if (!marked[start]) continue;
    marked[start] = false;
    const stack = [start];
    let [x1, y1, x2, y2, pixels] = [columns, rows, 0, 0, 0];
    const cells = [];
    while (stack.length > 0) {
      const cell = stack.pop();
      const column = cell % columns;
      const row = Math.floor(cell / columns);
      cells.push(cell);
      pixels += counts[cell];
      [x1, y1, x2, y2] = [Math.min(x1, column), Math.min(y1, row), Math.max(x2, column + 1), Math.max(y2, row + 1)];
      for (let dy = -1; dy <= 1; dy += 1) {
        for (let dx = -1; dx <= 1; dx += 1) {
          const [c, r] = [column + dx, row + dy];
          if (c >= 0 && r >= 0 && c < columns && r < rows && marked[r * columns + c]) {
            marked[r * columns + c] = false;
            stack.push(r * columns + c);
          }
        }
      }
    }
    const sums = [[0, 0, 0], [0, 0, 0]];
    let n = 0;
    for (const cell of cells) {
      const [left, top] = [(cell % columns) * size, Math.floor(cell / columns) * size];
      for (let y = top; y < Math.min(height, top + size); y += 1) {
        for (let x = left; x < Math.min(width, left + size); x += 1) {
          const i = y * width + x;
          if (!diff[i]) continue;
          n += 1;
          for (let c = 0; c < 3; c += 1) {
            sums[0][c] += web.data[i * 4 + c];
            sums[1][c] += app.data[i * 4 + c];
          }
        }
      }
    }
    areas.push({ rect: [x1 * CELL, y1 * CELL, (x2 - x1) * CELL, (y2 - y1) * CELL], pixels, colours: sums.map((sum) => sum.map((s) => Math.round(s / Math.max(1, n)))) });
  }
  areas.sort((p, q) => q.pixels - p.pixels);
  return { share: (100 * differing) / outside, outside, differing, areas, diff: { width, height, data }, coveredWeb, coveredApp };
}

/** The elements that are at an area: the box that fits it best on each side. */
export function nameAreas(areas, webBoxes, appBoxes) {
  const best = (boxes, rect) => {
    let found = null;
    let score = 0;
    for (const box of boxes) {
      const shared = overlap(box.rect, rect);
      if (shared === 0) continue;
      const fits = shared / (area(box.rect) + area(rect) - shared);
      if (fits > score) [found, score] = [box, fits];
    }
    if (!found) return "nothing";
    return `${found.name}${found.words ? ` “${found.words.slice(0, 24)}”` : ""}`;
  };
  return areas.map((a) => ({ ...a, web: best(webBoxes, a.rect), app: best(appBoxes, a.rect) }));
}

/** The smallest painted box around a text. */
function around(boxes, rect) {
  const inside = (box) => overlap(box.rect, rect) > 0.9 * area(rect) && area(box.rect) > area(rect) * 1.05;
  const painted = (box) => box.fill[3] > 0 || box.border || box.shadow;
  return boxes.filter((box) => inside(box) && painted(box)).sort((a, b) => area(a.rect) - area(b.rect))[0];
}

/** The boxes that both sides should have: their place, size, fill and corners. */
export function compareBoxes(web, app, titles, pairs) {
  const largest = (boxes) => boxes.sort((a, b) => area(b.rect) - area(a.rect))[0];
  const wanted = [
    ["sidebar", web.boxes.filter((b) => b.area === "sidebar"), app.boxes.filter((b) => b.key === "sidebar")],
    ["tab of the thread", web.boxes.filter((b) => b.rect[1] < 44 && b.rect[0] >= 256 && b.rect[2] > 100 && b.rect[2] < 400 && b.radius >= 6 && (b.fill[3] > 0 || b.border || b.shadow)), app.boxes.filter((b) => b.key === "tab")],
    ["conversation", web.boxes.filter((b) => b.area === "conversation"), app.boxes.filter((b) => b.key === "panel")],
    ["message field, card", web.boxes.filter((b) => b.rect[1] > 600 && b.rect[2] > 400 && b.radius >= 12 && (b.fill[3] > 0 || b.border || b.shadow)), app.boxes.filter((b) => b.key === "composer")],
    ["send button", web.boxes.filter((b) => /"(Submit|Send)[^"]*"|"Stop/.test(b.name)), app.boxes.filter((b) => b.key === "send" || b.key === "stop")],
  ];
  for (const title of titles) {
    wanted.push([
      `card “${title}”`,
      web.boxes.filter((b) => b.name.startsWith(`button "${title},`)),
      app.boxes.filter((b) => b.key === "card" && b.label?.startsWith(title)),
    ]);
  }
  const rows = wanted.map(([name, w, a]) => ({ name, web: largest(w), app: largest(a) }));
  for (const [name, words] of [["code block", "fn next"], ["table header", "Reading"], ["your message", "The fog signal starts"], ["tool output", "running 14 tests"], ["command", "thread 'fog_that_flickers'"]]) {
    const pair = pairs.find((p) => p.how !== "place" && p.web.text.includes(words));
    if (!pair) continue;
    const [w, a] = [around(web.boxes, pair.web.rect), around(app.boxes, pair.app.rect)];
    // With no box of its own, the next one around is the whole list: that side has none.
    rows.push({ name: `around ${name}`, web: w, app: w && a && area(a.rect) > 4 * area(w.rect) ? undefined : a });
  }
  return rows
    .filter((row) => row.web || row.app)
    .map((row) => {
      const { web: w, app: a } = row;
      if (!w || !a) return { ...row, off: true, notes: [`only the ${w ? "web" : "app"} has it`] };
      const notes = [];
      const names = ["x", "y", "width", "height"];
      for (let i = 0; i < 4; i += 1) if (Math.abs(a.rect[i] - w.rect[i]) > 1) notes.push(`${names[i]} ${a.rect[i] > w.rect[i] ? "+" : ""}${round(a.rect[i] - w.rect[i])}`);
      if (Math.abs(a.radius - w.radius) > 0.5) notes.push(`radius ${round(w.radius)} → ${round(a.radius)}`);
      if (Math.abs(a.fill[3] - w.fill[3]) > 0.04 || (w.fill[3] > 0 && apart(a.fill, w.fill) > 2)) notes.push(`fill ${hex(w.fill)} → ${hex(a.fill)}`);
      return { ...row, off: notes.length > 0, notes };
    });
}

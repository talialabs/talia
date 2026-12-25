// `<canvas>` as scripts see it. What they draw is drawn by the app (`canvas/mod.rs`), which answers
// `__blitz_host`; here are the objects, and what a script reads back from them.
(() => {
  "use strict";
  const host = __blitz_host;
  const element = Object.getPrototypeOf(document.documentElement);
  const tag = (el) => String(el?.tagName ?? "").toLowerCase();
  const step = Symbol("step");

  // By canvas: its number at the host and its context.
  const contexts = new WeakMap();
  // By gradient or pattern: how to hand it to the host.
  const inks = new WeakMap();

  const positive = (radius) => {
    if (radius < 0) throw new DOMException(`The radius provided (${radius}) is negative.`, "IndexSizeError");
  };
  const corners = (radii) => {
    const isList = typeof radii === "object" && typeof radii?.[Symbol.iterator] === "function";
    const all = (isList ? [...radii] : [radii]).map((one) =>
      typeof one === "object" && one ? [Number(one.x ?? 0), Number(one.y ?? 0)] : [Number(one), Number(one)]);
    if (!all.length || all.length > 4) throw new RangeError(`${all.length} radii provided. Between one and four radii are necessary.`);
    if (all.some(([x, y]) => x < 0 || y < 0)) throw new RangeError("Radius value is negative.");
    const [a, b = a, c = a, d = b] = all;
    return [...a, ...b, ...c, ...d];
  };
  const coefficients = (given) => {
    const matrix = given ?? {};
    return [
      matrix.a ?? matrix.m11 ?? 1, matrix.b ?? matrix.m12 ?? 0, matrix.c ?? matrix.m21 ?? 0,
      matrix.d ?? matrix.m22 ?? 1, matrix.e ?? matrix.m41 ?? 0, matrix.f ?? matrix.m42 ?? 0,
    ].map(Number);
  };

  // What contexts and paths have in common.
  const lines = {
    closePath() { this[step]("closePath"); },
    moveTo(x, y) { this[step]("moveTo", x, y); },
    lineTo(x, y) { this[step]("lineTo", x, y); },
    quadraticCurveTo(ax, ay, x, y) { this[step]("quadraticCurveTo", ax, ay, x, y); },
    bezierCurveTo(ax, ay, bx, by, x, y) { this[step]("bezierCurveTo", ax, ay, bx, by, x, y); },
    rect(x, y, width, height) { this[step]("rect", x, y, width, height); },
    arc(x, y, radius, from, to, isLeft = false) {
      positive(radius);
      this[step]("arc", x, y, radius, from, to, Boolean(isLeft));
    },
    ellipse(x, y, rx, ry, tilt, from, to, isLeft = false) {
      positive(rx);
      positive(ry);
      this[step]("ellipse", x, y, rx, ry, tilt, from, to, Boolean(isLeft));
    },
    arcTo(ax, ay, bx, by, radius) {
      positive(radius);
      this[step]("arcTo", ax, ay, bx, by, radius);
    },
    roundRect(x, y, width, height, radii = 0) {
      this[step]("roundRect", x, y, width, height, corners(radii));
    },
  };
  const take = (prototype) => {
    for (const [name, value] of Object.entries(lines)) {
      Object.defineProperty(prototype, name, { value, writable: true, configurable: true });
    }
  };

  class Path2D {
    #steps = [];
    constructor(from) {
      if (from instanceof Path2D) this.#steps = [...from.#steps];
      else if (from !== undefined) this.#steps.push(["svg", String(from)]);
    }
    [step](...all) { this.#steps.push(all); }
    addPath(path, matrix) { this.#steps.push([path.#steps.slice(), coefficients(matrix)]); }
    static walk(steps, id) {
      for (const [name, ...given] of steps) {
        if (typeof name === "string") { host(name, id, ...given); continue; }
        host("within", id, ...given[0]);
        Path2D.walk(name, id);
        host("without", id);
      }
    }
    static on(path, id) { Path2D.walk(path.#steps, id); }
  }
  const walk = Path2D.on;
  delete Path2D.on;
  take(Path2D.prototype);

  class CanvasGradient {
    #stops = [];
    constructor(kind, numbers) {
      if (!Array.isArray(numbers)) throw new TypeError("Illegal constructor");
      inks.set(this, (id, which) => host("ink", id, which, kind, numbers, this.#stops));
    }
    addColorStop(offset, color) {
      offset = Number(offset);
      if (!Number.isFinite(offset)) throw new TypeError("The provided double value is non-finite.");
      if (offset < 0 || offset > 1) throw new DOMException(`The provided value (${offset}) is outside the range (0.0, 1.0).`, "IndexSizeError");
      const found = host("color", String(color));
      if (!found) throw new DOMException(`The value provided ('${color}') could not be parsed as a color.`, "SyntaxError");
      this.#stops.push(offset, ...found);
    }
  }
  const gradient = (kind, numbers) => {
    numbers = numbers.map(Number);
    if (!numbers.every(Number.isFinite)) throw new TypeError("The provided double value is non-finite.");
    return new CanvasGradient(kind, numbers);
  };

  class CanvasPattern {
    #matrix = [1, 0, 0, 1, 0, 0];
    constructor(id) {
      if (typeof id !== "number") throw new TypeError("Illegal constructor");
      inks.set(this, (context, which) => host("ink", context, which, "pattern", this.#matrix, [], id));
    }
    setTransform(matrix) { this.#matrix = coefficients(matrix); }
  }

  class TextMetrics {}
  const measured = [
    "width", "actualBoundingBoxLeft", "actualBoundingBoxRight", "actualBoundingBoxAscent",
    "actualBoundingBoxDescent", "fontBoundingBoxAscent", "fontBoundingBoxDescent",
    "emHeightAscent", "emHeightDescent", "hangingBaseline", "alphabeticBaseline",
    "ideographicBaseline",
  ];

  class ImageData {
    constructor(first, second, third) {
      const isGiven = typeof first === "object";
      const width = Math.trunc(isGiven ? second : first);
      const height = Math.trunc((isGiven ? third : second) ?? first.length / 4 / width);
      if (!(width > 0) || !(height > 0)) throw new DOMException("The source width or height is zero or not a number.", "IndexSizeError");
      if (isGiven && first.length !== width * height * 4) throw new DOMException("The input data length is not equal to (4 * width * height).", "InvalidStateError");
      const data = isGiven ? first : new Uint8ClampedArray(width * height * 4);
      const kept = (value) => ({ value, enumerable: true });
      Object.defineProperties(this, {
        width: kept(width), height: kept(height), data: kept(data), colorSpace: kept("srgb"),
      });
    }
  }

  // What `drawImage` and patterns may take: an `<img>`, or the number of a canvas.
  const pictured = (source) => {
    const found = contexts.get(source);
    if ((found || tag(source) === "canvas") && !(source.width && source.height)) {
      throw new DOMException("The image argument is a canvas element with a width or height of 0.", "InvalidStateError");
    }
    if (found) return found.id;
    if (tag(source) === "img") return source;
    if (tag(source) === "canvas") return -1;
    throw new TypeError("The provided value is not of type '(CSSImageValue or HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or OffscreenCanvas or SVGImageElement or VideoFrame)'.");
  };

  const usual = {
    fillStyle: "#000000", strokeStyle: "#000000", globalAlpha: 1, lineWidth: 1, lineCap: "butt",
    lineJoin: "miter", miterLimit: 10, lineDashOffset: 0, shadowColor: "rgba(0, 0, 0, 0)",
    shadowBlur: 0, shadowOffsetX: 0, shadowOffsetY: 0, font: "10px sans-serif",
    textAlign: "start", textBaseline: "alphabetic", direction: "inherit", letterSpacing: "0px",
    wordSpacing: "0px", globalCompositeOperation: "source-over", imageSmoothingEnabled: true,
    // These are only remembered.
    imageSmoothingQuality: "low", fontKerning: "auto", fontStretch: "normal",
    fontVariantCaps: "normal", textRendering: "auto", lang: "inherit", filter: "none",
  };
  const remembered = new Set(Object.keys(usual).slice(-7));

  class CanvasRenderingContext2D {
    #id;
    #own = { ...usual };
    #dashes = [];
    #saved = [];
    constructor(canvas, id, attributes) {
      if (typeof id !== "number") throw new TypeError("Illegal constructor");
      this.#id = id;
      Object.defineProperty(this, "canvas", { value: canvas, enumerable: true });
      Object.defineProperty(this, "getContextAttributes", { value: () => ({ ...attributes }) });
    }
    static {
      take(this.prototype);
      for (const name of Object.keys(usual)) {
        Object.defineProperty(this.prototype, name, {
          get() { return this.#own[name]; },
          set(value) { this.#set(name, value); },
          enumerable: true, configurable: true,
        });
      }
      for (const name of ["beginPath", "translate", "scale", "rotate", "transform", "clearRect"]) {
        const value = function (...given) { host(name, this.#id, ...given); };
        Object.defineProperty(this.prototype, name, { value, writable: true, configurable: true });
      }
    }
    static fresh(context) {
      context.#own = { ...usual };
      context.#dashes = [];
      context.#saved = [];
    }
    [step](name, ...given) { host(name, this.#id, ...given); }
    #set(name, value) {
      if (inks.has(value)) {
        if (name === "fillStyle" || name === "strokeStyle") this.#own[name] = value;
        return;
      }
      if (typeof value !== "number" && typeof value !== "boolean") value = String(value);
      if (value === this.#own[name]) return;
      if (name === "filter" && value !== "none" && value !== "") host("needs", "a filter on a canvas");
      if (remembered.has(name)) { this.#own[name] = value; return; }
      const kept = host("set", this.#id, name, name === "imageSmoothingEnabled" ? Boolean(value) : value);
      if (kept !== null) this.#own[name] = kept;
    }
    #ink(which) { inks.get(this.#own[`${which}Style`])?.(this.#id, which); }
    #along(given, draw) {
      if (!(given[0] instanceof Path2D)) return draw(given);
      host("enter", this.#id);
      try {
        walk(given[0], this.#id);
        return draw(given.slice(1));
      } finally {
        host("leave", this.#id);
      }
    }

    save() {
      this.#saved.push([{ ...this.#own }, this.#dashes]);
      host("save", this.#id);
    }
    restore() {
      const before = this.#saved.pop();
      if (!before) return;
      [this.#own, this.#dashes] = before;
      host("restore", this.#id);
    }
    reset() {
      host("size", this.#id, this.canvas.width, this.canvas.height);
      CanvasRenderingContext2D.fresh(this);
    }
    isContextLost() { return false; }

    setTransform(...given) {
      const numbers = given.length > 1 ? given : coefficients(given[0]);
      host("setTransform", this.#id, ...numbers);
    }
    resetTransform() { host("setTransform", this.#id, 1, 0, 0, 1, 0, 0); }
    getTransform() { return new DOMMatrix(host("getTransform", this.#id)); }
    setLineDash(dashes) {
      const all = [...dashes].map(Number);
      if (!all.every((one) => Number.isFinite(one) && one >= 0)) return;
      this.#dashes = all.length % 2 ? [...all, ...all] : all;
      host("setLineDash", this.#id, this.#dashes);
    }
    getLineDash() { return [...this.#dashes]; }

    fill(...given) {
      this.#along(given, ([rule = "nonzero"]) => { this.#ink("fill"); host("fill", this.#id, rule); });
    }
    stroke(...given) {
      this.#along(given, () => { this.#ink("stroke"); host("stroke", this.#id); });
    }
    clip(...given) {
      this.#along(given, ([rule = "nonzero"]) => { host("clip", this.#id, rule); });
    }
    isPointInPath(...given) {
      return this.#along(given, ([x, y, rule = "nonzero"]) => host("isPointInPath", this.#id, x, y, rule));
    }
    isPointInStroke(...given) {
      return this.#along(given, ([x, y]) => host("isPointInStroke", this.#id, x, y));
    }
    fillRect(x, y, width, height) {
      this.#ink("fill");
      host("fillRect", this.#id, x, y, width, height);
    }
    strokeRect(x, y, width, height) {
      this.#ink("stroke");
      host("strokeRect", this.#id, x, y, width, height);
    }
    // A width that is `undefined` is one that is not given.
    fillText(text, x, y, most) {
      this.#ink("fill");
      host("fillText", this.#id, String(text), x, y, ...(most === undefined ? [] : [most]));
    }
    strokeText(text, x, y, most) {
      this.#ink("stroke");
      host("strokeText", this.#id, String(text), x, y, ...(most === undefined ? [] : [most]));
    }
    measureText(text) {
      const numbers = host("measureText", this.#id, String(text));
      const metrics = new TextMetrics();
      measured.forEach((name, at) => { metrics[name] = numbers[at]; });
      return metrics;
    }

    createLinearGradient(...given) { return gradient("linear", given.slice(0, 4)); }
    createRadialGradient(...given) {
      positive(given[2]);
      positive(given[5]);
      return gradient("radial", given.slice(0, 6));
    }
    createConicGradient(...given) { return gradient("conic", given.slice(0, 3)); }
    createPattern(source, repeats) {
      const id = host("pattern", pictured(source), repeats || "repeat");
      // A canvas nothing was drawn on is a pattern that paints nothing, an `<img>` is none until
      // its picture is there.
      return id === null && tag(source) === "img" ? null : new CanvasPattern(id ?? 0);
    }

    drawImage(source, ...given) {
      if (![2, 4, 8].includes(given.length)) throw new TypeError(`Valid arities are: [3, 5, 9], but ${given.length + 1} arguments provided.`);
      host("drawImage", this.#id, pictured(source), ...given);
    }
    createImageData(first, second) {
      return first instanceof ImageData ? new ImageData(first.width, first.height)
        : new ImageData(Math.abs(first), Math.abs(second));
    }
    getImageData(...given) {
      const [x, y, width, height] = given.map(Math.trunc);
      if (!width || !height) throw new DOMException("The source width or height is 0.", "IndexSizeError");
      const bytes = host("getImageData", this.#id, x, y, width, height);
      return new ImageData(new Uint8ClampedArray(bytes), Math.abs(width), Math.abs(height));
    }
    putImageData(image, x, y, left = 0, top = 0, width = image.width, height = image.height) {
      host("putImageData", this.#id, image.data, image.width, x, y, left, top, width, height);
    }
    drawFocusIfNeeded() {}
  }
  const fresh = CanvasRenderingContext2D.fresh;
  delete CanvasRenderingContext2D.fresh;

  const open = (canvas, node, options) => {
    const attributes = { alpha: options?.alpha !== false, desynchronized: false, colorSpace: "srgb", willReadFrequently: false };
    const id = host("canvas", node, canvas.width, canvas.height, !attributes.alpha);
    const context = new CanvasRenderingContext2D(canvas, id, attributes);
    contexts.set(canvas, { id, context });
    return context;
  };
  const contextOf = (canvas, node, kind, options) => {
    const known = contexts.get(canvas);
    if (kind === "2d") return known?.context ?? open(canvas, node, options);
    if (!known) host("needs", String(kind));
    return null;
  };
  const resize = (canvas) => {
    const known = contexts.get(canvas);
    if (!known) return;
    host("size", known.id, canvas.width, canvas.height);
    fresh(known.context);
  };

  const side = (value) => Math.max(0, Math.trunc(Number(value)) || 0);
  class OffscreenCanvas {
    #sides;
    constructor(width, height) {
      this.#sides = [side(width), side(height)];
      open(this, null);
    }
    get width() { return this.#sides[0]; }
    set width(value) { this.#sides[0] = side(value); resize(this); }
    get height() { return this.#sides[1]; }
    set height(value) { this.#sides[1] = side(value); resize(this); }
    getContext(kind, options) { return contextOf(this, null, kind, options); }
    transferToImageBitmap() {
      const made = copy(this, 0, 0, this.width, this.height);
      resize(this);
      return made;
    }
    convertToBlob() { return Promise.reject(new DOMException("Encoding failed.", "EncodingError")); }
  }
  class ImageBitmap extends OffscreenCanvas {
    close() { this.width = 0; }
  }
  const copy = (source, x, y, width, height) => {
    const made = new ImageBitmap(Math.abs(width), Math.abs(height));
    const context = made.getContext("2d");
    if (source instanceof ImageData) context.putImageData(source, -x, -y);
    else context.drawImage(source, x, y, width, height, 0, 0, made.width, made.height);
    return made;
  };
  const createImageBitmap = async (source, ...given) => {
    const [x, y, width, height] = given.length >= 4 ? given
      : [0, 0, source.naturalWidth || source.width, source.naturalHeight || source.height];
    if (!width || !height) throw new DOMException("The source image could not be decoded.", "InvalidStateError");
    return copy(source, x, y, width, height);
  };

  // Drawing on a canvas starts over when it is given a size, also the one it has.
  let watches = false;
  const watch = () => {
    if (watches) return;
    watches = true;
    for (const name of ["width", "height"]) {
      const own = Object.getOwnPropertyDescriptor(element, name);
      Object.defineProperty(element, name, {
        ...own,
        set(value) { own.set.call(this, value); resize(this); },
      });
    }
    for (const name of ["setAttribute", "removeAttribute"]) {
      const own = element[name];
      element[name] = function (attribute, ...rest) {
        own.call(this, attribute, ...rest);
        if (contexts.has(this) && /^(width|height)$/i.test(attribute)) resize(this);
      };
    }
  };

  // An `<img>` is as large as it is shown, and else as its picture.
  for (const [name, at] of [["width", 0], ["height", 1]]) {
    const own = Object.getOwnPropertyDescriptor(element, name);
    Object.defineProperty(element, name, {
      ...own,
      get() {
        if (tag(this) !== "img") return own.get.call(this);
        const shown = Math.round(this.getBoundingClientRect()[name]);
        return shown || own.get.call(this) || host("imageSize", this)[at];
      },
    });
    const natural = `natural${name[0].toUpperCase()}${name.slice(1)}`;
    Object.defineProperty(element, natural, {
      configurable: true,
      get() { return tag(this) === "img" ? host("imageSize", this)[at] : undefined; },
    });
  }

  const only = (el) => {
    if (tag(el) !== "canvas") throw new TypeError("Illegal invocation");
  };
  for (const [name, value] of Object.entries({
    getContext(kind, options) {
      only(this);
      watch();
      return contextOf(this, this, kind, options);
    },
    toDataURL() {
      only(this);
      if (!contexts.has(this)) open(this, this);
      return host("toDataURL", contexts.get(this).id);
    },
    toBlob(call) { only(this); setTimeout(() => call(null), 0); },
    transferControlToOffscreen() { only(this); host("needs", "a canvas in a worker"); return new OffscreenCanvas(this.width, this.height); },
    captureStream() { only(this); host("needs", "a canvas as a video"); return null; },
    decode() { return Promise.resolve(); },
  })) {
    if (!(name in element)) Object.defineProperty(element, name, { value, writable: true, configurable: true });
  }

  class HTMLCanvasElement {
    static [Symbol.hasInstance](el) { return tag(el) === "canvas"; }
  }
  for (const [name, value] of Object.entries({
    CanvasRenderingContext2D, CanvasGradient, CanvasPattern, HTMLCanvasElement, ImageBitmap,
    ImageData, OffscreenCanvas, Path2D, TextMetrics, createImageBitmap,
  })) {
    if (!(name in globalThis)) Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
    // Chart.js knows a gradient by what `toString` says.
    if (value.prototype) Object.defineProperty(value.prototype, Symbol.toStringTag, { value: name, configurable: true });
  }
})();

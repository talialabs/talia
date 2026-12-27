// talia's own entry in the Dock, by `osascript -l JavaScript`. It changes the Dock's settings as any program of the person can,
// and asks macOS for no permission: neither Accessibility nor control of another app.
//
//   look <app>    {"managed": bool, "kept": how many entries, "made": when the app was made that each was made for}
//   renew <app>   {"done": bool, "why": words}: a new entry in the same place, and the Dock begins anew
//
// Every other entry has to be what it was, or all is put back. It goes on when talia quits.
ObjC.import("Foundation");
const KEY = "persistent-apps";
const me = Application.currentApplication();
me.includeStandardAdditions = true;

function settings() {
  const dock = $.NSUserDefaults.alloc.initWithSuiteName("com.apple.dock");
  dock.synchronize;
  return dock;
}

// Whether a profile of the Mac's owner holds what is in the Dock, or that it does not change.
function managed() {
  const dock = settings();
  return [KEY, "contents-immutable", "static-only"].some((key) => Boolean(dock.objectIsForcedForKey(key)));
}

function entries() {
  const all = settings().arrayForKey(KEY);
  return all.isNil() ? $.NSArray.array : $.NSArray.arrayWithArray(all);
}

function write(all) {
  const dock = settings();
  dock.setObjectForKey(all, KEY);
  dock.synchronize;
}

// Where the app of an entry lies. A space between entries has none.
function place(entry) {
  const url = entry.valueForKeyPath("tile-data.file-data._CFURLString");
  if (url.isNil()) return "";
  const whole = $.NSURL.URLWithString(url);
  return whole.isNil() ? "" : ObjC.unwrap(whole.path) || "";
}

function own(all, app) {
  const at = [];
  for (let i = 0; i < all.count; i++) if (place(all.objectAtIndex(i)) === app) at.push(i);
  return at;
}

// What the person's own Dock runs as, or "".
const process = () => me.doShellScript('/usr/bin/pgrep -x -u "$(/usr/bin/id -u)" Dock || true').trim();

function anew() {
  const before = process();
  me.doShellScript("/usr/bin/killall Dock || true");
  for (let i = 0; i < 100; i++) {
    const now = process();
    if (now && now !== before) {
      // It reads its settings first, and writes what it adds to them.
      delay(2);
      return process() === now;
    }
    delay(0.1);
  }
  return false;
}

// Only where the app lies and its name. The rest is the Dock's to add, and its mark of the file ("book") is what the
// old picture hangs on: with that mark an entry keeps it, also when it is taken out and put back.
function fresh(entry) {
  const data = $.NSMutableDictionary.dictionary;
  for (const key of ["file-data", "file-label"]) {
    const value = entry.valueForKeyPath(`tile-data.${key}`);
    if (!value.isNil()) data.setObjectForKey(value, key);
  }
  const next = $.NSMutableDictionary.dictionary;
  next.setObjectForKey(data, "tile-data");
  next.setObjectForKey($("file-tile"), "tile-type");
  return next;
}

const mark = (entry) => entry.valueForKeyPath("tile-data.book");

// Whether `now` is `before` but for talia's own entries, which are there and new.
function differs(before, now, mine, app) {
  if (now.count !== before.count) return `${now.count} entries, not ${before.count}`;
  for (let i = 0; i < before.count; i++) {
    const [is, was] = [now.objectAtIndex(i), before.objectAtIndex(i)];
    if (mine.includes(i)) {
      if (place(is) !== app) return `another entry at ${i}`;
      if (!mark(was).isNil() && mark(was).isEqual(mark(is))) return `the entry at ${i} is still the old one`;
    } else if (!is.isEqual(was)) return `the entry at ${i} is not what it was`;
  }
  return "";
}

function renew(app) {
  if (managed()) return { done: false, why: "managed" };
  const before = entries();
  const mine = own(before, app);
  if (mine.length === 0) return { done: false, why: "not kept" };
  const next = $.NSMutableArray.arrayWithArray(before);
  for (const i of mine) next.replaceObjectAtIndexWithObject(i, fresh(before.objectAtIndex(i)));
  let why = "";
  try {
    write(next);
    why = anew() ? differs(before, entries(), mine, app) : "the Dock did not come back";
  } catch (error) {
    why = String(error);
  }
  // The Dock may write what it was about to add when it is told to end, over what is put back: then once more.
  for (let i = 0; why && i < 3; i++) {
    write(before);
    anew();
    if (entries().isEqual(before)) break;
  }
  return { done: !why, why };
}

function look(app) {
  const all = entries();
  const made = own(all, app).map((i) => {
    const book = mark(all.objectAtIndex(i));
    if (book.isNil()) return null;
    const values = $.NSURL.resourceValuesForKeysFromBookmarkData($(["NSURLCreationDateKey"]), book);
    const date = values.isNil() ? values : values.objectForKey("NSURLCreationDateKey");
    return date.isNil() ? null : Math.round(date.timeIntervalSince1970 * 1000);
  });
  return { managed: managed(), kept: made.length, made };
}

function run([what, app]) {
  return JSON.stringify(what === "renew" ? renew(app) : look(app));
}

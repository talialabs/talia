// Writes expected/browser_import.json: made-up homes with made-up browsers in them, and what upstream's own importer
// (`apps/desktop/src/preview/BrowserImport/BrowserImport.ts`) lists there and would write into its browser. Electron's
// cookie store, the Keychain and the keyring's helper are stand-ins; everything between is upstream's. The homes are in the
// file too, as text, so that the test here makes the same ones. No browser and no keyring of this computer is touched.
// Needs `. scripts/upstream-env.sh`, then `node browser_import.mjs`.
import * as Crypto from "node:crypto";
import * as Fs from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import * as Path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { pathToFileURL } from "node:url";

const HOST = "made-up-host";
const RUNS = 1; // the first process: always there
const OVER = 2147483646; // more than a system gives out
const PASSWORD = "made-up password";

const desktop = Path.join(process.env.TALIA_UPSTREAM, "apps/desktop");
const stand = {
  electron: "export const app = {}, BrowserWindow = {}, session = {}, systemPreferences = {}, dialog = {}; export default {};",
  "@napi-rs/keyring":
    "export class AsyncEntry { constructor(...of) { this.of = of; } async getPassword() { return globalThis.keychain(...this.of); } }",
};
// What this file asks for is looked up as the desktop app's own files would find it.
const parentURL = String(pathToFileURL(Path.join(desktop, "src/x.ts")));
registerHooks({
  resolve: (name, context, next) =>
    stand[name]
      ? { url: `data:text/javascript,${encodeURIComponent(stand[name])}`, shortCircuit: true }
      : next(name, context.parentURL === import.meta.url ? { ...context, parentURL } : context),
});
const get = (name) => import(name);
const mine = (path) => import(pathToFileURL(Path.join(desktop, "src", path)));
const Effect = await get("effect/Effect");
const Layer = await get("effect/Layer");
const NodeServices = await get("@effect/platform-node/NodeServices");
const HostProcess = await get("@t3tools/shared/HostProcess");
const BrowserSession = await mine("preview/BrowserSession.ts");
const DesktopManagedPolicy = await mine("app/DesktopManagedPolicy.ts");
const { readManagedPolicyFile } = await get("@t3tools/shared/managedPolicyFile");
const BrowserImport = await mine("preview/BrowserImport/BrowserImport.ts");
const { LinuxBrowserSecretPath } = await mine("preview/BrowserImport/LinuxBrowserSecret.ts");

// ---- made-up files

const hex = (bytes) => `x'${Buffer.from(bytes).toString("hex")}'`;
const word = (value) => (value === null ? "null" : typeof value === "number" ? String(value) : value instanceof Uint8Array ? hex(value) : `'${value.replaceAll("'", "''")}'`);
const row = (table, values) => `insert into ${table} values (${values.map(word).join(", ")})`;
const key = (password, rounds) => Crypto.pbkdf2Sync(password, "saltysalt", rounds, 16, "sha1");
const mac = key(PASSWORD, 1003);
const linux = key(PASSWORD, 1);
const peanuts = key("peanuts", 1);
const empty = key("", 1);
const sealed = (prefix, value, by) => {
  const cipher = Crypto.createCipheriv("aes-128-cbc", by, Buffer.alloc(16, 0x20));
  return Buffer.concat([Buffer.from(prefix), cipher.update(value), cipher.final()]);
};
const bound = (host, value) => Buffer.concat([Crypto.createHash("sha256").update(host).digest(), Buffer.from(value)]);
/** 2030-01-01 in Chromium's microseconds since 1601. */
const LATER = "13537929600000000";

const chromium = (version, cookies, { text = false } = {}) => [
  "create table meta (key text primary key, value)",
  row("meta", ["version", text ? String(version) : version]),
  `create table cookies (host_key text, name text, value text, encrypted_value blob, path text, expires_utc integer,
    is_secure integer, is_httponly integer, samesite integer${version >= 15 ? ", top_frame_site_key text" : ""})`,
  ...cookies.map((one) => {
    const values = [
      one.host ?? "app.example", one.name ?? "session", one.plain ?? "", one.sealed ?? new Uint8Array(), one.path ?? "/",
      "EXPIRES", one.secure ?? 1, one.httpOnly ?? 0, one.sameSite ?? -1, ...(version >= 15 ? [one.partition ?? ""] : []),
    ];
    return row("cookies", values).replace("'EXPIRES'", one.expires ?? "0");
  }),
];
const firefox = (version, cookies) => [
  `pragma user_version = ${version}`,
  `create table moz_cookies (host text, name text, value text, path text, expiry integer, isSecure integer, isHttpOnly integer,
    sameSite integer, originAttributes text${version >= 10 && version <= 14 ? ", rawSameSite integer" : ""})`,
  ...cookies.map((one) =>
    row("moz_cookies", [
      one.host ?? ".fox.example", one.name ?? "session", one.value ?? "made-up", one.path ?? "/", one.expiry ?? 0, one.secure ?? 1,
      one.httpOnly ?? 0, one.sameSite === undefined ? 1 : one.sameSite, one.origin ?? "",
      ...(version >= 10 && version <= 14 ? [one.raw === undefined ? 1 : one.raw] : []),
    ]),
  ),
];
const safariCookie = ({ domain = ".apple.example", name = "session", path = "/", value = "made-up", flags = 0, expiry = 0 }) => {
  const strings = [domain, name, path, value].map((one) => Buffer.from(`${one}\0`));
  const head = Buffer.alloc(56);
  let at = 56;
  strings.forEach((one, index) => {
    head.writeUInt32LE(at, 16 + index * 4);
    at += one.length;
  });
  head.writeUInt32LE(at, 0);
  head.writeUInt32LE(flags, 8);
  head.writeDoubleLE(expiry, 40);
  return Buffer.concat([head, ...strings]);
};
const safariPage = (cookies, { order = cookies.map((_, index) => index) } = {}) => {
  const head = Buffer.alloc(12 + cookies.length * 4);
  head.writeUInt32BE(0x100, 0);
  head.writeUInt32LE(cookies.length, 4);
  const starts = [];
  let at = head.length;
  for (const one of cookies) {
    starts.push(at);
    at += one.length;
  }
  order.forEach((which, index) => head.writeUInt32LE(starts[which], 8 + index * 4));
  return Buffer.concat([head, ...cookies]);
};
const safari = (pages, trailer = Buffer.alloc(0)) => {
  const head = Buffer.alloc(8 + pages.length * 4);
  head.write("cook", 0, "latin1");
  head.writeUInt32BE(pages.length, 4);
  pages.forEach((page, index) => head.writeUInt32BE(page.length, 8 + index * 4));
  return Buffer.concat([head, ...pages, trailer]);
};
const changed = (bytes, change) => {
  const copy = Buffer.from(bytes);
  change(copy);
  return copy;
};
const list = Buffer.from("made-up list");
const trailer = Buffer.concat([Buffer.alloc(8), Buffer.from([0, 0, 0, list.length]), list]);

const text = (value) => ({ text: value });
const sql = (value) => ({ sql: value });
const raw = (value) => ({ hex: Buffer.from(value).toString("hex") });
const names = (cache) => text(JSON.stringify({ profile: { info_cache: cache }, other: [1] }));

const HELIUM = "Library/Application Support/net.imput.helium";
const SAFARI = "Library/Containers/com.apple.Safari/Data/Library";
const UUID = "0F3A9C52-1111-4222-8333-ABCDEFABCDEF";
const OTHER = "1b2c3d4e-1111-4222-8333-abcdefabcdef";
const one = (more = {}) => chromium(24, [{ sealed: sealed("v10", bound("app.example", "made-up"), mac), ...more }]);
const fox = (more = {}) => firefox(15, [more]);
const jar = safari([safariPage([safariCookie({})])]);
const tabs = (rows) =>
  sql([
    "create table bookmarks (title text, external_uuid text, parent integer, type integer, subtype integer, deleted integer, order_index integer)",
    ...rows.map((values) => row("bookmarks", values)),
  ]);

const cases = [
  { name: "nothing", platform: "darwin", home: {} },
  { name: "nothing", platform: "linux", home: {} },
  {
    name: "every browser of a Mac",
    platform: "darwin",
    home: Object.fromEntries([
      ...["Google/Chrome", "Chromium", "Microsoft Edge", "BraveSoftware/Brave-Browser", "Vivaldi", "com.operasoftware.Opera", "Arc/User Data", "net.imput.helium"].map(
        (folder) => [`Library/Application Support/${folder}/Default/Network/Cookies`, sql(one())],
      ),
      [`${SAFARI}/Cookies/Cookies.binarycookies`, raw(jar)],
      ["Library/Application Support/Firefox/Profiles/a.default/cookies.sqlite", sql(fox())],
      ["Library/Application Support/zen/Profiles/b.default/cookies.sqlite", sql(fox())],
    ]),
  },
  {
    name: "every browser of a Linux",
    platform: "linux",
    home: Object.fromEntries([
      ...["google-chrome", "chromium", "microsoft-edge", "BraveSoftware/Brave-Browser", "vivaldi", "opera", "net.imput.helium"].map((folder) => [
        `.config/${folder}/Default/Cookies`,
        sql(chromium(24, [{ sealed: sealed("v11", bound("app.example", "made-up"), linux) }])),
      ]),
      [".mozilla/firefox/a.default/cookies.sqlite", sql(fox())],
      [".config/zen/b.default/cookies.sqlite", sql(fox())],
    ]),
  },
  {
    name: "other folders for the settings",
    platform: "linux",
    config: "settings",
    chrome: "chromes",
    home: {
      "chromes/google-chrome/Default/Cookies": sql(chromium(23, [{ sealed: sealed("v10", "made-up", peanuts) }])),
      "settings/chromium/Default/Cookies": sql(chromium(23, [])),
      "settings/vivaldi/Default/Cookies": sql(chromium(23, [])),
      ".config/opera/Default/Cookies": sql(chromium(23, [])),
      "settings/zen/x/cookies.sqlite": sql(fox()),
    },
  },
  {
    name: "Helium with several profiles",
    platform: "darwin",
    home: {
      [`${HELIUM}/Local State`]: names({
        Default: { name: "  Work  ", more: 1 },
        "Profile 1": { name: " " },
        "Profile 2": {},
        "../../elsewhere": { name: "Out" },
        "..": { name: "Out" },
        "a\\b": { name: "Out" },
      }),
      [`${HELIUM}/Default/Network/Cookies`]: sql(
        chromium(24, [
          { name: "bound", sealed: sealed("v10", bound("app.example", "kept"), mac), expires: LATER, httpOnly: 1, sameSite: 1 },
          { host: ".app.example", name: "domain", sealed: sealed("v10", bound(".app.example", "für alle; \"1,2\""), mac), sameSite: 0 },
          { host: "wrong.example", name: "moved", sealed: sealed("v10", bound("other.example", "drop"), mac) },
          { host: ".wrong.example", name: "short", sealed: sealed("v10", "short", mac) },
          { host: "key.example", name: "other-key", sealed: sealed("v10", bound("key.example", "drop"), linux) },
          { host: "cut.example", name: "cut", sealed: sealed("v10", bound("cut.example", "drop"), mac).subarray(0, 40) },
          { host: "bare.example", name: "bare", sealed: Buffer.from("v10") },
          { host: "apart.example", name: "apart", plain: "drop", partition: "https://top.example" },
          { host: "v11.example", name: "v11", sealed: sealed("v11", bound("v11.example", "drop"), linux) },
          { host: "plain.example", name: "plain", plain: "as it is", secure: 0, sameSite: 2, path: "/only here" },
          { host: "old.example", name: "bytes", sealed: bound("old.example", "not enciphered") },
          { host: "old2.example", name: "bytes", sealed: Buffer.from("not bound") },
          { host: "nothing.example", name: "", sealed: sealed("v10", bound("nothing.example", ""), mac) },
          { host: "[::1]", name: "number", plain: "1", secure: 0 },
          { host: "::1", name: "number", plain: "1", secure: 0 },
          { host: "bad.example", name: "no-text", sealed: sealed("v10", Buffer.concat([bound("bad.example", ""), Buffer.from([0xff, 0x41, 0xc3])]), mac) },
          { host: "over.example", name: "over", plain: "1", expires: "13000000000000001", sameSite: 7 },
          { host: "never.example", name: "never", plain: "1", expires: "-1" },
        ]),
      ),
      // The one that an older version left behind.
      [`${HELIUM}/Default/Cookies`]: sql(chromium(10, [])),
      [`${HELIUM}/Profile 1/Cookies`]: sql(chromium(14, [{ plain: "old" }, { name: "b", sealed: sealed("v10", "old", mac) }])),
      [`${HELIUM}/Profile 3/Cookies`]: sql(one()),
    },
  },
  {
    name: "Local State that is not as it should be",
    platform: "darwin",
    home: {
      [`${HELIUM}/Local State`]: text('{"profile":{"info_cache":{"Default":{"name":1}}}}'),
      [`${HELIUM}/Profile 9/Cookies`]: sql(one()),
      [`${HELIUM}/Default/Cookies`]: sql(one()),
      [`${HELIUM}/Empty/x`]: text(""),
      "Library/Application Support/Chromium/Local State": text("{"),
      "Library/Application Support/Chromium/Default/Cookies": sql(one()),
      "Library/Application Support/Vivaldi/Local State": text('{"profile":null}'),
      "Library/Application Support/Vivaldi/Default/Cookies": sql(one()),
      "Library/Application Support/Google/Chrome/Local State": names({ Gone: { name: "Gone" } }),
      "Library/Application Support/Google/Chrome/Default/Cookies": sql(one()),
      "Library/Application Support/BraveSoftware/Brave-Browser/Local State": names({ "/": {} }),
      "Library/Application Support/BraveSoftware/Brave-Browser/Default/Cookies": sql(one()),
    },
  },
  {
    name: "databases that are not as they should be",
    platform: "darwin",
    home: Object.fromEntries(
      Object.entries({
        "Google/Chrome": text("no database"),
        Chromium: sql(["create table something (a)"]),
        "Microsoft Edge": sql(one().filter((line) => !line.startsWith("insert into meta"))),
        "BraveSoftware/Brave-Browser": sql(one().map((line) => line.replace("'version', 24", "'version', 'many'"))),
        Vivaldi: sql([...one(), "insert into cookies (host_key) values ('half.example')"]),
        "com.operasoftware.Opera": sql(chromium(24, [{ plain: "text" }], { text: true })),
        "Arc/User Data": sql(chromium(23, [{ plain: "none" }]).map((line) => line.replace("x''", "'text'"))),
        "net.imput.helium": sql(chromium(23, [{ plain: "far", expires: "9223372036854775807" }])),
      }).map(([folder, file]) => [`Library/Application Support/${folder}/Default/Cookies`, file]),
    ),
  },
  ...[
    ["a Mac's Keychain without the password", "darwin", null],
    ["a Mac's Keychain that is not allowed", "darwin", "refused"],
    ["a keyring without the password", "linux", 2],
    ["a keyring that stays locked", "linux", 3],
    ["no keyring", "linux", 4],
    ["a keyring with an empty password", "linux", ""],
  ].map(([name, platform, secret]) => ({
    name,
    platform,
    secret,
    home:
      platform === "darwin"
        ? { [`${HELIUM}/Default/Cookies`]: sql(one()) }
        : {
            ".config/net.imput.helium/Default/Cookies": sql(chromium(24, [{ sealed: sealed("v11", bound("app.example", "a"), linux) }])),
            ".config/chromium/Default/Cookies": sql(
              chromium(24, [
                { sealed: sealed("v11", bound("app.example", "a"), linux) },
                { host: "ten.example", sealed: sealed("v10", bound("ten.example", "b"), peanuts) },
              ]),
            ),
            ".config/opera/Default/Cookies": sql(
              chromium(24, [{ sealed: sealed("v11", bound("app.example", "a"), linux), partition: "https://top.example" }]),
            ),
          },
  })),
  {
    name: "a Linux with an empty password",
    platform: "linux",
    home: {
      ".config/chromium/Default/Cookies": sql(
        chromium(24, [
          { name: "ten", sealed: sealed("v10", bound("app.example", "a"), empty) },
          { name: "eleven", sealed: sealed("v11", bound("app.example", "b"), empty) },
          { name: "peanuts", sealed: sealed("v11", bound("app.example", "c"), peanuts) },
        ]),
      ),
    },
  },
  {
    name: "Chromiums that run, and that do not",
    platform: "darwin",
    home: Object.fromEntries(
      Object.entries({
        "Google/Chrome": { link: `${HOST}-${RUNS}` },
        Chromium: { link: `${HOST}-${OVER}` },
        "Microsoft Edge": { link: `another-host-${OVER}` },
        "BraveSoftware/Brave-Browser": { link: `${HOST}-` },
        Vivaldi: { link: `-${OVER}` },
        "com.operasoftware.Opera": text("no link"),
        "Arc/User Data": { link: `${HOST}-0` },
        "net.imput.helium": { link: `${HOST}-99999999999999` },
      }).flatMap(([folder, lock]) => [
        [`Library/Application Support/${folder}/SingletonLock`, lock],
        [`Library/Application Support/${folder}/Default/Cookies`, sql(one())],
      ]),
    ),
  },
  ...[
    ["runs", `127.0.0.1:+${RUNS}`],
    ["is over", `127.0.0.1:+${OVER}`],
    ["is over, without a plus", `127.0.0.1:${OVER}`],
    ["runs by the name's own number", `127.0.1.1:+${RUNS}`],
    ["is over by the name's own number", `127.0.1.1:+${OVER}`],
    ["is another computer's", `192.0.2.7:+${OVER}`],
    ["is no number", "127.0.0.1:+x"],
    ["is something else", "nothing"],
  ].map(([name, link]) => ({
    name: `a Firefox whose lock ${name}`,
    platform: "linux",
    home: { ".mozilla/firefox/a.default/cookies.sqlite": sql(fox()), ".mozilla/firefox/a.default/lock": { link } },
  })),
  {
    name: "a Firefox that was closed",
    platform: "linux",
    home: { ".mozilla/firefox/a.default/cookies.sqlite": sql(fox()), ".mozilla/firefox/a.default/.parentlock": text("") },
  },
  {
    name: "Firefox's profiles",
    platform: "darwin",
    outside: { "elsewhere/cookies.sqlite": sql(fox({ value: "elsewhere" })) },
    home: {
      "Library/Application Support/Firefox/profiles.ini": text(
        [
          "[General]", "StartWithLastProfile=1", "", "[Profile1]", "Name = Home ", "IsRelative=1", "Path=Profiles/a.default/", "Default=1",
          "[Profile0]", "name=", "path=./Profiles//b.dev", "[Install4F96D1932A9F858E]", "Default=Profiles/a.default", "Path=Profiles/none",
          "[Profile2]", "Name=Outside", "IsRelative=0", "Path=OUTSIDE/elsewhere", "[Profile3]", "Name=Away", "IsRelative=1", "Path=../../../elsewhere",
          "[Profile4]", "Name=Whole", "IsRelative=1", "Path=OUTSIDE/elsewhere", "[Profile5]", "IsRelative=0", "Path=Profiles/a.default",
          "[Profile6]", "IsRelative=2", "Path=Profiles/a.default", "[Profile7]", "Name=Gone", "Path=Profiles/gone", "[Profile8]", "Name=None",
          "[profile9]", "Name=Back", "Path=../Firefox/Profiles/c", "[ProfileX]", "Path=Profiles/a.default",
        ].join("\r\n"),
      ),
      "Library/Application Support/Firefox/Profiles/a.default/cookies.sqlite": sql(
        firefox(16, [
          { expiry: 1893456000999, httpOnly: 1 },
          { host: "fox.example", name: "never", expiry: -1, secure: 0 },
          { name: "contained", origin: "^userContextId=2" },
          { name: "none", sameSite: 0 },
          { name: "strict", sameSite: 2 },
          { name: "unset", sameSite: 256 },
          { name: "null", sameSite: null },
        ]),
      ),
      "Library/Application Support/Firefox/Profiles/b.dev/cookies.sqlite": sql(
        firefox(12, [
          { name: "lax", expiry: 1893456000 },
          { name: "lax-by-default", raw: 0 },
          { name: "none", sameSite: 0, raw: 0 },
          { name: "no-raw", raw: null },
        ]),
      ),
      "Library/Application Support/Firefox/Profiles/c/cookies.sqlite": sql(firefox(15, [{ expiry: 1893456000 }, { name: "raw", sameSite: 1 }])),
    },
  },
  {
    name: "Firefoxes without a list, and broken ones",
    platform: "linux",
    home: {
      ".mozilla/firefox/profiles.ini": text("[Profile0]\nPath=gone\n"),
      ".mozilla/firefox/b/cookies.sqlite": sql(fox()),
      ".mozilla/firefox/a/cookies.sqlite": text("no database"),
      ".mozilla/firefox/c/x": text(""),
      "snap/firefox/common/.mozilla/firefox/profiles.ini": text("[Profile0]\nName=Snap\nPath=s\n"),
      "snap/firefox/common/.mozilla/firefox/s/cookies.sqlite": sql(fox({ value: "snap" })),
      ".zen/z/cookies.sqlite": sql(["create table moz_cookies (originAttributes text)", "insert into moz_cookies values ('')"]),
      ".var/app/app.zen_browser.zen/zen/f/cookies.sqlite": sql(fox({ value: "flatpak" })),
    },
  },
  {
    name: "Safari's profiles",
    platform: "darwin",
    home: {
      [`${SAFARI}/Safari/SafariTabs.db`]: tabs([
        ["Second", UUID, 0, 1, 2, 0, 2],
        [" ", "DefaultProfile", 0, 1, 2, 0, 1],
        [null, OTHER, 0, 1, 2, 0, 3],
        ["Deleted", "2b2c3d4e-1111-4222-8333-abcdefabcdef", 0, 1, 2, 1, 4],
        ["No number", "x", 0, 1, 2, 0, 5],
      ]),
      [`${SAFARI}/Cookies/Cookies.binarycookies`]: raw(
        safari(
          [
            safariPage(
              [
                safariCookie({ flags: 5, expiry: 946684800.75 }),
                safariCookie({ domain: "host.example", name: "none", path: "", value: "" }),
                safariCookie({ domain: "", name: "nowhere" }),
                safariCookie({ name: "" }),
              ],
              { order: [2, 0, 3, 1] },
            ),
            safariPage([safariCookie({ name: "zweite", value: "für", flags: 4 })]),
          ],
          trailer,
        ),
      ),
      [`${SAFARI}/WebKit/WebsiteDataStore/${UUID.toLowerCase()}/Cookies/Cookies.binarycookies`]: raw(safari([], Buffer.alloc(8))),
    },
  },
  {
    name: "Safari without names",
    platform: "darwin",
    home: {
      [`${SAFARI}/Cookies/Cookies.binarycookies`]: raw(jar),
      [`${SAFARI}/WebKit/WebsiteDataStore/${UUID}/Cookies/Cookies.binarycookies`]: raw(jar),
      [`${SAFARI}/WebKit/WebsiteDataStore/${OTHER}/Cookies/x`]: text(""),
      [`${SAFARI}/WebKit/WebsiteDataStore/other/Cookies/Cookies.binarycookies`]: raw(jar),
    },
  },
  ...Object.entries({
    "no beginning": Buffer.from("cool\0\0\0\0"),
    "a short beginning": Buffer.from("cook\0\0\0"),
    "more pages than there are": changed(jar, (it) => it.writeUInt32BE(2, 4)),
    "a great many pages": changed(jar, (it) => it.writeUInt32BE(0xffffffff, 4)),
    "a page that is too long": changed(jar, (it) => it.writeUInt32BE(jar.length, 8)),
    "a page that is too short": changed(jar, (it) => it.writeUInt32BE(8, 8)),
    "a great many cookies": changed(jar, (it) => it.writeUInt32LE(0xffffffff, 16)),
    "a cookie in the table": changed(jar, (it) => it.writeUInt32LE(12, 20)),
    "a cookie past the end": changed(jar, (it) => it.writeUInt32LE(9999, 20)),
    "a cookie that is too long": changed(jar, (it) => it.writeUInt32LE(9999, 28)),
    "a cookie that is too short": changed(jar, (it) => it.writeUInt32LE(20, 28)),
    "a name in the head": changed(jar, (it) => it.writeUInt32LE(8, 28 + 20)),
    "a name at the end": changed(jar, (it) => it.writeUInt32LE(it.readUInt32LE(28), 28 + 20)),
    "a value without an end": changed(jar, (it) => it.write("x", it.length - 1)),
    "two in one place": safari([safariPage([safariCookie({}), safariCookie({ name: "b" })], { order: [0, 0] })]),
    "no number as its end": safari([safariPage([safariCookie({ expiry: Number.NaN })])]),
    "a rest of four": Buffer.concat([jar, Buffer.alloc(4)]),
    "a rest that says another length": Buffer.concat([jar, changed(trailer, (it) => it.writeUInt32BE(5, 8))]),
    "a short list": Buffer.concat([jar, trailer]),
  }).map(([name, bytes]) => ({ name: `a Safari file with ${name}`, platform: "darwin", home: { [`${SAFARI}/Cookies/Cookies.binarycookies`]: raw(bytes) } })),
];

// ---- upstream's answers

const make = (root, files, outside) => {
  for (const [name, file] of Object.entries(files)) {
    const path = Path.join(root, name);
    Fs.mkdirSync(Path.dirname(path), { recursive: true });
    if (file.link !== undefined) Fs.symlinkSync(file.link, path);
    else if (file.hex !== undefined) Fs.writeFileSync(path, Buffer.from(file.hex, "hex"));
    else if (file.text !== undefined) Fs.writeFileSync(path, file.text.replaceAll("OUTSIDE", outside));
    else {
      const database = new DatabaseSync(path);
      for (const statement of file.sql) database.exec(statement);
      database.close();
    }
  }
};

const answers = [];
for (const { name, platform, home: files, outside: others = {}, secret = PASSWORD, config, chrome } of cases) {
  const folder = Fs.realpathSync(Fs.mkdtempSync(Path.join(tmpdir(), "browser-import-")));
  try {
    const [home, outside, helper, asked] = ["home", "outside", "helper", "asked"].map((one) => Path.join(folder, one));
    Fs.mkdirSync(home);
    make(home, files, outside);
    make(outside, others, outside);
    // What upstream's program for the keyring does: the password, or a number that says why not.
    Fs.writeFileSync(helper, `#!/bin/sh\necho "$1" >> '${asked}'\n${typeof secret === "number" ? `exit ${secret}` : `printf %s '${secret}'`}\n`, { mode: 0o755 });
    globalThis.keychain = (...of) => {
      Fs.appendFileSync(asked, `${of.join("/")}\n`);
      if (secret === "refused") throw new Error("User canceled the operation.");
      return secret ?? undefined;
    };
    let set = [];
    const store = { cookies: { set: async (cookie) => void set.push(cookie), flushStore: async () => {} } };
    const environment = {
      HOME: home,
      PATH: process.env.PATH,
      ...(config && { XDG_CONFIG_HOME: Path.join(home, config) }),
      ...(chrome && { CHROME_CONFIG_HOME: Path.join(home, chrome) }),
    };
    const layers = [
      Layer.succeed(BrowserSession.BrowserSession, { getSession: () => Effect.succeed(store) }),
      DesktopManagedPolicy.layerTest(),
      Layer.succeed(HostProcess.Environment, environment),
      Layer.succeed(HostProcess.Platform, platform),
      Layer.succeed(HostProcess.Hostname, HOST),
      Layer.succeed(HostProcess.Addresses, Effect.succeed(new Set(["127.0.0.1", "127.0.1.1"]))),
      Layer.succeed(LinuxBrowserSecretPath, helper),
      NodeServices.layer,
    ];
    const all = layers.reduce((one, other) => Layer.merge(one, other));
    const run = (effect) => Effect.runPromise(effect.pipe(Effect.provide(all)));
    const importer = await run(BrowserImport.make);
    const short = (value) => JSON.parse(JSON.stringify(value).replaceAll(home, "HOME").replaceAll(outside, "OUTSIDE"));
    const sources = await run(importer.listSources);
    const imports = [];
    for (const source of sources) {
      for (const profile of source.profiles) {
        set = [];
        const input = { sourceId: source.id, sourceProfileDirectory: profile.directory, targetProfileId: "p" };
        const done = await run(
          importer.importCookies({ input, scope: "s", persistent: true }).pipe(
            Effect.match({ onSuccess: (result) => ({ ...result }), onFailure: ({ reason }) => ({ reason }) }),
          ),
        );
        imports.push(short({ source: source.id, directory: profile.directory, ...done, cookies: set }));
      }
    }
    const keys = Fs.existsSync(asked) ? Fs.readFileSync(asked, "utf8").trim().split("\n") : [];
    answers.push({ name, platform, config, chrome, secret, files, outside: others, answer: { sources: short(sources), imports, keys } });
  } finally {
    Fs.rmSync(folder, { recursive: true });
  }
}

// ---- what a policy says of it

const policy = (more = {}) => JSON.stringify({ schemaVersion: 1, organization: "Example Corp", ...more });
const policies = [];
const place = Fs.mkdtempSync(Path.join(tmpdir(), "browser-import-policy-"));
for (const said of [
  policy(),
  policy({ limits: {} }),
  policy({ limits: { browserCookieImport: true } }),
  policy({ limits: { browserCookieImport: false } }),
  policy({ limits: { browserCookieImport: false, clients: ["desktop"], telemetry: true }, organization: " Example Corp " }),
  policy({ limits: { clients: ["desktop"] } }),
  policy({ limits: { browserCookieImport: null } }),
  policy({ limits: { browserCookieImport: "no" } }),
  policy({ limits: { browserCookieImport: true, browserCookieExport: false } }),
  policy({ limits: null }),
  policy({ more: true }),
  policy({ schemaVersion: 2 }),
  "",
  "{",
]) {
  const file = Path.join(place, "policy.json");
  Fs.writeFileSync(file, said);
  const read = readManagedPolicyFile(file).pipe(Effect.map((document) => ({ source: file, document })));
  const asked = BrowserImport.checkBrowserImportPolicy(read).pipe(
    Effect.match({ onSuccess: () => null, onFailure: (error) => error.message.replaceAll(file, "FILE") }),
    Effect.provide(NodeServices.layer),
  );
  policies.push({ policy: said, forbidden: await Effect.runPromise(asked) });
}
Fs.rmSync(place, { recursive: true });

const lines = (all) => `[\n${all.map((one) => JSON.stringify(one)).join(",\n")}\n]`;
Fs.writeFileSync(
  Path.join(import.meta.dirname, "expected/browser_import.json"),
  `{"homes": ${lines(answers)},\n"policies": ${lines(policies)}}\n`,
);
console.log(policies.map((one) => `${one.policy}: ${one.forbidden}`).join("\n"));
console.log(answers.map((one) => `${one.platform} ${one.name}: ${one.answer.sources.filter((s) => !s.unavailable).map((s) => `${s.id} ${s.profiles.length}`).join(", ")}; ${one.answer.imports.map((i) => i.reason ?? `${i.imported}/${i.skipped}`).join(" ")}`).join("\n"));
process.exit(0);

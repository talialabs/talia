// Writes tests/fixtures/session-files.json: whether upstream takes a native
// session of `agy` to belong to another folder than the one asked for. Each
// case says what is on disk; `{root}` is a folder of its own.
import * as fs from "node:fs";
import * as path from "node:path";
import * as os from "node:os";
import * as NodeSqlite from "node:sqlite";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const Files = await load("apps/server/src/provider/acp/AntigravitySessionFiles.ts");

const ID = "047c62f6-607b-44db-bfbe-f83b67e9e8b1";
const uri = (name) => `file://{root}/${name}`;
const row = (more) => ({ session: ID, workspaces: [], flat: [], ...more });
const inCheckout = row({ workspaces: [uri("checkout"), uri("attachments")], flat: [uri("checkout"), uri("attachments")] });
const base = (name, more) => ({ name, id: ID, rows: [inCheckout], meta: null, cwd: "{root}/checkout", ...more });
const elsewhere = { cwd: "{root}/worktree" };
const cases = [
  base("the folder of the session"),
  base("another folder", elsewhere),
  base("one of its folders", { cwd: "{root}/attachments" }),
  base("folders in the nested field only", { rows: [row({ workspaces: [uri("checkout")] })] }),
  base("folders in the flat field only", { rows: [row({ flat: [uri("checkout")] })] }),
  base("other folders in the flat field only", { rows: [row({ flat: [uri("checkout")] })], ...elsewhere }),
  base("other fields around them", { rows: [{ ...inCheckout, noise: true }], ...elsewhere }),
  base("a record without the id", { rows: [{ ...inCheckout, session: null }], ...elsewhere }),
  base("a record of another session", { rows: [{ ...inCheckout, session: "another" }], ...elsewhere }),
  base("no folders", { rows: [row({})], ...elsewhere }),
  base("a corrupt record", { rows: [{ corrupt: true }], ...elsewhere }),
  base("no record", { rows: [], ...elsewhere }),
  base("two records", { rows: [inCheckout, inCheckout], ...elsewhere }),
  base("no database", { rows: null, ...elsewhere }),
  base("an address that is no file", { rows: [row({ flat: ["https://example.com/x"] })], ...elsewhere }),
  base("one bad address among good ones", { rows: [row({ flat: [uri("checkout"), "nope"] })], ...elsewhere }),
  base("a space in the name", { rows: [row({ flat: [uri("with%20space")] })], cwd: "{root}/with space" }),
  base("through a link", { cwd: "{root}/link" }),
  base("a slash at the end", { cwd: "{root}/checkout/" }),
  base("a folder that is gone", { rows: [row({ flat: [uri("gone")] })], cwd: "{root}/gone" }),
  base("not the folder that is gone", { cwd: "{root}/gone" }),
  base("the sidecar names the folder", { meta: '{"cwd":"{root}/checkout"}', rows: null }),
  base("the sidecar names another", { meta: '{"cwd":"{root}/worktree"}' }),
  base("the sidecar compares the text", { meta: '{"cwd":"{root}/link"}' }),
  base("a sidecar that does not read", { meta: "{", ...elsewhere }),
  base("a sidecar without a folder", { meta: '{"other":1}', ...elsewhere }),
  base("a database behind a link", { linked: true, ...elsewhere }),
  base("an id that is none", { id: "s-1", rows: [{ ...inCheckout, session: null }], ...elsewhere }),
];

const varint = (value) => {
  const bytes = [];
  for (; value >= 0x80; value = Math.floor(value / 0x80)) bytes.push((value & 0x7f) | 0x80);
  return [...bytes, value];
};
const field = (number, value) => {
  const bytes = typeof value === "string" ? new TextEncoder().encode(value) : value;
  return [...varint(number * 8 + 2), ...varint(bytes.length), ...bytes];
};
function blob({ session, workspaces, flat, noise, corrupt }, root) {
  if (corrupt) return new Uint8Array(10).fill(0xff);
  const at = (text) => text.replaceAll("{root}", root);
  return Uint8Array.from([
    ...(noise ? [...varint(2 * 8), ...varint(300), ...varint(3 * 8 + 1), 1, 2, 3, 4, 5, 6, 7, 8] : []),
    ...workspaces.flatMap((it) => field(1, Uint8Array.from(field(1, at(it))))),
    ...(session === null ? [] : field(6, session)),
    ...flat.flatMap((it) => field(7, at(it))),
    ...(noise ? [...varint(9 * 8 + 5), 1, 2, 3, 4] : []),
  ]);
}

function lay(root, { id, rows, meta, linked }) {
  for (const name of ["checkout", "worktree", "attachments", "with space"]) fs.mkdirSync(path.join(root, name));
  fs.symlinkSync(path.join(root, "checkout"), path.join(root, "link"));
  const conversations = path.join(root, "profile", "antigravity-acp", "conversations");
  fs.mkdirSync(conversations, { recursive: true });
  if (rows !== null) {
    const file = path.join(conversations, `${id}.db`);
    const target = linked ? path.join(root, "elsewhere.db") : file;
    const database = new NodeSqlite.DatabaseSync(target);
    database.exec("CREATE TABLE trajectory_metadata_blob (id TEXT PRIMARY KEY, data BLOB)");
    const insert = database.prepare("INSERT INTO trajectory_metadata_blob (id, data) VALUES (?, ?)");
    rows.forEach((it, at) => insert.run(String(at), blob(it, root)));
    database.close();
    if (linked) fs.symlinkSync(target, file);
  }
  if (meta !== null) fs.writeFileSync(path.join(conversations, `${id}.meta`), meta.replaceAll("{root}", root));
}

const answered = [];
for (const it of cases) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "agy-files-")));
  lay(root, it);
  const elsewhere = await Effect.runPromise(
    Files.antigravitySessionBelongsToOtherWorkspace({
      profileDirectory: path.join(root, "profile"),
      sessionId: it.id,
      cwd: it.cwd.replaceAll("{root}", root),
    }).pipe(Effect.provide(NodeServices.layer)),
  );
  fs.rmSync(root, { recursive: true, force: true });
  answered.push({ ...it, elsewhere });
}
fs.writeFileSync(path.join(crate, "tests/fixtures/session-files.json"), `${JSON.stringify(answered, null, 1)}\n`);
console.log(`${answered.length} cases, ${answered.filter((it) => it.elsewhere).length} of them elsewhere`);

// Writes expected/file_tables.json: what the redesigned web app's table of a file makes of CSV and
// TSV (filePreviewDelimiter, parseDelimitedPreview, delimitedColumnKinds, and the letters of a
// column without a name, columnLabel).
// Needs `. scripts/upstream-env.sh`, then `node file_tables.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const SHARED = ["delimitedPreview.ts", "image.ts"];

const show = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8", maxBuffer: 1 << 24 });
// The shared files are taken at the web app's commit, whatever the checkout holds.
const copy = mkdtempSync(join(tmpdir(), "file-tables-"));
for (const name of SHARED) writeFileSync(join(copy, name), show(`packages/shared/src/${name}`));
const { filePreviewDelimiter, parseDelimitedPreview, delimitedColumnKinds } = await import(
  join(copy, "delimitedPreview.ts")
);
rmSync(copy, { recursive: true });
const table = show("apps/web/src/components/files/VirtualTablePreview.tsx");
const found = table.match(/function columnLabel[\s\S]*?\n}\n/)[0];
const columnLabel = new Function(`${stripTypeScriptTypes(found)}; return columnLabel;`)();

const NAMES = ["a.csv", "B.CSV", "a.tsv", "x/y.Tsv", "a.txt", "csv", "a.csv.bak", "a.ssv"];

const TEXTS = [
  "",
  "a,b\n1,2\n",
  "a,b\r\n1,2\r\n",
  "a,b\r1,2",
  "\uFEFFa,b\n1,2\n",
  "\n\r\na,b\n\n1,2\n",
  'a,b\n"x,y","say ""hi"""\n',
  'a,b\n"two\nlines",z\n',
  'a,b\n"never closed,1\n',
  'a,b\nin"side,2\n',
  'a,b\n"closed"after,2\n',
  "a;b;c\n1;2;3\n4;5;6\n",
  "name;price, in euro\nx;1\ny;2\n",
  "a,b;c\n1,2\n3,4\n",
  "sep=;\na,b;c\n",
  '"sep=;"\na,b;c\n',
  '"sep=;",price\n1,2\n',
  "a;b\n",
  '"a";"b"\n1;2\n',
  '"a,x";b\n1;2\n',
  "title\nx;y\nz;w\n",
  "a\tb\n1\t2\n",
  "a,b,c\n1\n1,2,3,4\n",
  "h\n" + "v\n".repeat(3),
  "é,漢\n1,2\n",
  ",\n,\n",
  "a,b\n1,",
  '"q""",x\n',
];

const parsed = [];
for (const text of TEXTS) {
  for (const delimiter of [",", "\t"]) {
    for (const inputComplete of [true, false]) {
      for (const maxColumns of [2, 1024]) {
        const got = parseDelimitedPreview(text, delimiter, {
          maxRows: 5_000_000,
          maxColumns,
          maxCellLength: 1 << 30,
          inputComplete,
        });
        parsed.push({ text, delimiter, inputComplete, maxColumns, rows: got.rows, truncated: got.truncated });
      }
    }
  }
}

const COLUMNS = [
  ["1", "2"],
  ["1,234.50", "-$3", "+€4%", "£.5", "¥7"],
  ["1,23", "4"],
  ["12,34,567"],
  ["$", "1"],
  ["-", "1"],
  [".", "1"],
  ["1.", "2"],
  ["1e5"],
  [" 3 ", "", "4"],
  ["", " "],
  ["2024-01-05", "2024-01-05T10:00", "2024-01-05 10:00:01.5Z", "2024-01-05T10:00+02:00", "2024-01-05T10:00-0230"],
  ["2024-1-05"],
  ["2024-01-05T10"],
  ["2024-01-05T10:00.5"],
  ["2024-01-05", "7"],
  ["7", "x"],
  ["１２"],
];
const kinds = COLUMNS.map((cells) => ({ cells, kind: delimitedColumnKinds(cells.map((cell) => [cell]), 1)[0] }));

const answers = {
  names: NAMES.map((name) => ({ name, delimiter: filePreviewDelimiter({ name }) })),
  parsed,
  kinds,
  labels: [0, 1, 25, 26, 27, 51, 52, 701, 702, 1023].map((index) => ({ index, label: columnLabel(index) })),
};
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/file_tables.json", import.meta.url), `${JSON.stringify(answers)}\n`);

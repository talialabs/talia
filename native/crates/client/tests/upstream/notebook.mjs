// Writes expected/notebook.json: made-up notebooks and what upstream's own `openNotebook` reads in
// them. Needs `. scripts/upstream-env.sh`, then `node notebook.mjs`.
import { deepStrictEqual } from "node:assert";
import { writeFileSync } from "node:fs";
import { registerHooks } from "node:module";

// Upstream's web sources leave the ending off their imports.
registerHooks({
  resolve(specifier, context, next) {
    try {
      return next(specifier, context);
    } catch (error) {
      if (!specifier.startsWith(".")) throw error;
      return next(`${specifier}.ts`, context);
    }
  },
});

const { openNotebook } = await import(
  `${process.env.TALIA_UPSTREAM}/apps/web/src/components/files/extendedDocumentPreview.ts`
);

const book = (cells, metadata = { language_info: { name: "python" } }) =>
  ({ nbformat: 4, metadata, cells });
const code = (...outputs) => ({ cell_type: "code", source: ["a = 1\n", "a"], outputs });
const data = (values) => ({ output_type: "display_data", data: values });
const stream = (name, text) => ({ output_type: "stream", name, text });
const PNG =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";

const notebooks = {
  kinds: book([
    { cell_type: "markdown", source: ["# Tides\n", "High water."] },
    { cell_type: "raw", source: "as it is" },
    { cell_type: "other" },
  ]),
  streams: book([
    code(
      stream("stdout", ["one\n"]),
      stream("stdout", "two\n"),
      stream("stderr", "\r 10%|#   |\r100%|####|\n"),
      stream("stdout", "\u001b[32mgreen\u001b[0m\n"),
      stream("stdout", "abc\b\bXY\n"),
      stream("stdout", "  \n"),
    ),
  ]),
  results: book([
    code(
      data({ "image/png": PNG, "text/plain": "<Figure>" }),
      data({ "text/plain": ["12"] }),
      data({ "text/plain": "<IPython.core.display.Markdown object>", "text/markdown": "**bold**" }),
      data({ "text/plain": "<IPython.core.display.Markdown object>", "text/markdown": " " }),
      data({ "text/markdown": ["| a |\n", "|---|"] }),
      data({ "text/plain": "", "text/html": "" }),
      data({}),
    ),
  ]),
  pages: book([
    code(data({ "text/html": "<b>12</b>", "text/plain": "12" }), data({ "text/html": "<b>x</b>" })),
  ]),
  errors: book([
    code({
      output_type: "error",
      ename: "ValueError",
      evalue: "no tide",
      traceback: ["-----", "\u001b[0;31mValueError\u001b[0m  Traceback", "line 4\n", "end"],
    }),
    code({ output_type: "error", ename: "KeyError", evalue: "'buoy'", traceback: [] }),
  ]),
  empty: book([], {}),
  python3: book([], { kernelspec: { name: "Python3" } }),
  julia: book([], { kernelspec: { name: "julia-1.11" } }),
  odd: book([], { language_info: { name: "C++ 17!" } }),
  old: { nbformat: 3, cells: [] },
};

// Too large to keep in the file: the Rust test builds the same, and this only holds upstream to it.
const limits = {
  many: book(Array.from({ length: 501 }, () => ({}))),
  long: book([{ cell_type: "code", source: "x".repeat(256_001) }]),
  crowded: book([code(...Array.from({ length: 101 }, () => data({ "text/plain": "1" })))]),
};

const read = ([name, notebook]) => {
  const file = JSON.stringify(notebook);
  try {
    const { language, cells } = openNotebook(new TextEncoder().encode(file));
    return { name, file, language, cells };
  } catch (error) {
    return { name, file, refused: error.failure?.code ?? error.code };
  }
};

deepStrictEqual(
  Object.entries(limits).map((one) => read(one).refused),
  ["notebook-unsupported", "notebook-cell-too-large", "notebook-too-many-outputs"],
);
const expected = Object.entries(notebooks).map(read);

writeFileSync(
  new URL("expected/notebook.json", import.meta.url),
  `${JSON.stringify(expected, null, 1)}\n`,
);

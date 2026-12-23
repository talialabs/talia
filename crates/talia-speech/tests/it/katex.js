// Stands for `katex`: the upstream recording uses it too
// (tests/upstream/record-formulas.mjs).
exports.renderToString = (tex, { output, displayMode, throwOnError }) => {
  if (output !== "mathml" || throwOnError !== true) throw new Error("asked for something else");
  if (tex.includes("bad")) throw new Error("no such command");
  if (tex.includes("nomath")) return "<span></span>";
  return `<span><math display="${displayMode}"><mi>${tex}</mi><annotation x="">${tex}</annotation></math></span>`;
};

import * as fs from "node:fs";
import * as path from "node:path";

// One node and one root a line, so that a change upstream reads as a diff.
const lines = (entries) => entries.join(",\n");

/** Writes the descriptions and gives their text. */
export function write(file, effect, nodes, roots) {
  const text = `{
"effect":${JSON.stringify(effect)},
"nodes":[
${lines(nodes.map((node) => JSON.stringify(node)))}
],
"roots":{
${lines(Object.entries(roots).map(([name, root]) => `${JSON.stringify(name)}:${JSON.stringify(root)}`))}
}
}
`;
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
  return text;
}

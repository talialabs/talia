// Adds the keys of lib/additions.mjs to the committed descriptions, without upstream.
//
//   node tools/schema-ast/additions.mjs
import * as fs from "node:fs";
import * as path from "node:path";

import { addNewerKeys } from "./lib/additions.mjs";
import { write } from "./lib/write.mjs";

const file = path.join(import.meta.dirname, "../../crates/talia-schema/data/schemas.json");
const { effect, nodes, roots } = JSON.parse(fs.readFileSync(file, "utf8"));
addNewerKeys(nodes);
write(file, effect, nodes, roots);

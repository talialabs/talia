// Stands for `onnxruntime-node` with Hex's cleanup tagger behind it: the host
// and upstream's tagger run as they are, under the real Node.js, and only the
// model's scores are made up. A word that starts with `z` is a filler, with `q`
// too for what Parakeet wrote, and one that starts with `h` gets a capital.
// The upstream recording uses this file too (tests/upstream/record-tagger.mjs).
const WIDTHS = [15, 64, 64, 4, 11];
const OUTPUTS = ["action_logits", "left_punct_proj", "right_punct_proj", "case_logits", "span_logits"];
// Of `<asr:parakeet>` in the made-up tokenizer.
const PARAKEET = 259n;

const { writeFileSync } = require("node:fs");

exports.env = {};
exports.Tensor = class {
  constructor(type, data, dims) {
    Object.assign(this, { type, data, dims });
  }
};
exports.InferenceSession = {
  async create(modelPath) {
    // Which process has the model.
    writeFileSync(`${modelPath}.pid`, String(process.pid));
    return {
      inputNames: ["input_ids", "attention_mask"],
      outputNames: OUTPUTS,
      async run({ input_ids }) {
        const ids = input_ids.data;
        const heads = WIDTHS.map((width) => new Float32Array(ids.length * width));
        for (let at = 0; at < ids.length; at++) {
          const [action, , , casing, span] = heads.map((head, h) =>
            head.subarray(at * WIDTHS[h], (at + 1) * WIDTHS[h]),
          );
          const filler = ids[at] === 122n || (ids[1] === PARAKEET && ids[at] === 113n);
          action[filler ? 3 : 0] = 20;
          casing[ids[at] === 104n ? 1 : 0] = 20;
          span[0] = 20;
        }
        return Object.fromEntries(
          OUTPUTS.map((name, h) => [name, { type: "float32", dims: [1, ids.length, WIDTHS[h]], data: heads[h] }]),
        );
      },
    };
  },
};

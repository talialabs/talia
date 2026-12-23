// Stands for `speech-rule-engine`: what it says tells which language it was
// set up for, how often it was, and how many formulas it has said. The
// upstream recording uses it too (tests/upstream/record-formulas.mjs).
let engine;
let setups = 0;
let said = 0;
exports.setupEngine = async (options) => {
  if (options.locale === "xx") throw new Error("no rules");
  engine = options;
  setups += 1;
};
exports.engineReady = async () => {};
exports.toSpeech = (mathml) => {
  said += 1;
  return `${setups}/${said} ${engine.locale} ${engine.domain} ${engine.modality}: ${mathml}`;
};

// Writes tests/fixtures/forms.json: what upstream's readers of Droid's, OMP's and
// OpenCode's forms make of these, and what they answer.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const from = "packages/provider-acp-registry/src/server/";
const { extractDroidElicitationForm } = await load(`${from}droidAcp.ts`);
const { extractOmpElicitationForm } = await load(`${from}ompAcp.ts`);
const { extractOpenCodeElicitationForm } = await load(`${from}opencodeAcp.ts`);
const readers = {
  droid: extractDroidElicitationForm,
  omp: extractOmpElicitationForm,
  opencode: extractOpenCodeElicitationForm,
};

const note = '\n\nAttached file "a \\"b\\".txt": "/tmp/a.txt"';
const text = { type: "string" };
const droidChoice = (extra = []) => ({
  type: "string",
  title: "Branch",
  description: "Which branch?",
  oneOf: [
    { const: "option_1", title: "main" },
    { const: "option_2", title: "dev" },
    { const: "other", title: "Other" },
    ...extra,
  ],
});
const droid = {
  properties: {
    question_1: droidChoice(),
    question_1_other: text,
    question_2: { ...droidChoice(), title: "Scope" },
    question_2_other: text,
  },
  required: ["question_1", "question_2"],
};
const droidAnswers = [
  { question_1: "option_1", question_2: "option_2" },
  { question_1: "another one", question_2: `option_2${note}` },
  { question_1: `typed${note}`, question_2: "option_1\n\nand more" },
  { question_1: "option_1" },
  { question_1: "  ", question_2: "option_1" },
  { question_1: ["option_1"], question_2: "option_1" },
];
const omp = {
  properties: {
    q0: {
      type: "string",
      title: "Which branch?",
      description: "  Branch  ",
      oneOf: [
        { const: "main", title: "Main", description: " the default " },
        { const: "dev", title: "Dev" },
      ],
    },
    q0__other: { type: "string", title: "Other (type your own)" },
    q1: { type: "string", title: "Sure?", oneOf: [{ const: "yes", title: "Yes" }] },
    q1__other: { type: "string", title: "Other (type your own)" },
  },
};
const ompAnswers = [
  { q0: "dev", q1: "yes" },
  { q0: "a tag" },
  {},
  { q0: "" },
  { q0: ["dev"] },
];
const custom = { type: "string", description: "Type your own answer" };
const opencode = {
  properties: {
    q0: {
      type: "string",
      title: "Branch",
      description: " Which branch? ",
      oneOf: [
        { const: "main", title: "Main" },
        { const: "", title: "None", description: "no branch" },
      ],
    },
    q0_custom: custom,
    q1: { type: "string", title: "Sure?", oneOf: [{ const: "yes", title: "Yes" }] },
    q2: { type: "string", title: "Why?" },
  },
};
const opencodeAnswers = [
  { q0: "main", q1: "yes", q2: "because" },
  { q0: "", q2: "  " },
  { q0: `main${note}`, q2: `because${note}` },
  { q0: `a tag${note}` },
  { q1: "no" },
  { q2: ["because"] },
  {},
];

const without = (form, key) => {
  const properties = { ...form.properties };
  delete properties[key];
  return { ...form, properties };
};
const changed = (form, key, value) => ({
  ...form,
  properties: { ...form.properties, [key]: value },
});

const cases = [
  ["droid", droid, droidAnswers],
  ["droid", { ...droid, required: ["question_1"] }],
  ["droid", { properties: droid.properties }],
  ["droid", without(droid, "question_2_other")],
  ["droid", changed(droid, "more", text)],
  ["droid", changed(droid, "question_1", droidChoice([{ const: "custom", title: "Own" }]))],
  ["droid", changed(droid, "question_1", { ...droidChoice(), title: " Branch" })],
  ["droid", changed(droid, "question_1", { ...droidChoice(), description: "" })],
  [
    "droid",
    changed(droid, "question_1", {
      ...droidChoice(),
      oneOf: [{ const: "option_1", title: "main" }],
    }),
  ],
  ["droid", changed(droid, "question_1", { ...droidChoice(), title: "  " })],
  ["droid", { properties: {}, required: [] }],
  ["omp", omp, ompAnswers],
  ["omp", without(omp, "q1__other")],
  ["omp", changed(omp, "q1__other", text)],
  ["omp", changed(omp, "note", text)],
  ["omp", changed(omp, "q1", { type: "string", title: "Sure?", oneOf: [] })],
  ["omp", changed(omp, "q1", { ...omp.properties.q1, description: 7 })],
  ["omp", changed(omp, "q1", { ...omp.properties.q1, title: "Sure? " })],
  ["omp", changed(omp, "q1", { ...omp.properties.q1, title: " " })],
  ["omp", changed(omp, "q1", { ...omp.properties.q1, oneOf: [{ const: " y ", title: "Y" }] })],
  ["omp", { properties: {} }],
  ["opencode", opencode, opencodeAnswers],
  ["opencode", changed(opencode, "q0_custom", { ...custom, description: "Other" })],
  ["opencode", changed(opencode, "q3_custom", custom)],
  ["opencode", changed(opencode, "more", text)],
  ["opencode", changed(opencode, "q2", { type: "string", title: "Why?", enum: ["a"] })],
  ["opencode", changed(opencode, "q1", { type: "boolean", title: "Sure?" })],
  ["opencode", { properties: { q0: { type: "string", title: "Why?" } } }],
];

const out = cases.map(([agent, schema, answers = []]) => {
  const params = { mode: "form", message: "", requestedSchema: schema };
  const form = readers[agent](params);
  return {
    agent,
    params,
    questions: form?.questions ?? null,
    answered: form ? answers.map((given) => [given, form.respond(given)]) : [],
  };
});
fs.writeFileSync(`${crate}tests/fixtures/forms.json`, `${JSON.stringify(out, null, 2)}\n`);

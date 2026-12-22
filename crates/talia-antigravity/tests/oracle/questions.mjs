// Writes tests/fixtures/questions.json: how upstream reads the questions of
// `agy` and the choices of its approvals, and what it answers.
import * as fs from "node:fs";
import * as path from "node:path";
import { crate, load } from "./upstream.mjs";

const Protocol = await load("apps/server/src/provider/acp/AntigravityProtocol.ts");

const long = "x".repeat(9000);
const option = (optionId, name, kind = "allow_once", meta) => ({ optionId, name, kind, ...(meta ? { _meta: meta } : {}) });
const asked = (title, options, toolCallId = "interaction_1") => ({
  sessionId: "s",
  toolCall: { toolCallId, kind: "other", ...(title === undefined ? {} : { title }) },
  options,
});

const questions = [
  asked("Which label?", [option("1", "Verified"), option("2", "Needs review")]),
  asked(undefined, [option(" choice: opaque ", "Keep")]),
  asked("   ", [option("1", "  "), option("2", "Same"), option("3", "Same")]),
  asked(long, [option("1", "y".repeat(700)), option("2", `${"z".repeat(508)}\u{1F600}${"z".repeat(30)}`)]),
  asked("Twice", [option("1", "A"), option("1", "B")]),
  asked("Blank id", [option(" ", "A")]),
  asked("Nothing to choose", []),
  asked("Run command", [option("1", "Allow")], "command-1"),
];
const replies = ["1", ["1"], "2", "Verified", "Same", "arbitrary", " choice: opaque ", "Keep", "", [], ["1", "2"], 5, null];
const permissions = questions.map((request) => {
  const question = Protocol.extractAntigravityUserInputQuestion(request);
  const id = request.toolCall.toolCallId;
  return {
    request,
    question: question ?? null,
    answers: [undefined, ...replies].map((reply) => {
      const answers = reply === undefined ? {} : { [id]: reply };
      return { answers, response: Protocol.makeAntigravityUserInputResponse(request, answers) ?? null };
    }),
  };
});

const warned = (meta) => [
  option("always", "Allow always", "allow_always", meta),
  option("once", "Allow", "allow_once"),
  option("no", "Deny", "reject_once"),
];
const approval = (options, toolCallId = "c1") => ({ sessionId: "s", toolCall: { toolCallId, kind: "execute" }, options });
const approvals = [
  approval(warned()),
  approval(warned({ "agy.security.warning": { severity: "high", title: "Risky", message: "  Files could run this again.  " } })),
  approval(warned({ "agy.security.warning": { title: "Only a title", message: " " } })),
  approval(warned({ "agy.security.warning": { message: "w".repeat(600) } })),
  approval(warned({ "agy.security.warning": { message: 4 } })),
  approval(warned({ "agy.security.warning": "text" })),
  approval([option(" ", "Allow"), option("no", "Deny", "reject_always")]),
  approval([option("no", "Deny", "reject_once")]),
  approval([option("1", "A")], "interaction_2"),
].map((request) => ({ request, options: Protocol.antigravityApprovalOptions(request) }));

const choice = (title, ...entries) => ({
  type: "string",
  ...(title === undefined ? {} : { title }),
  oneOf: entries.map(([value, name, description]) => ({
    const: value,
    ...(name === undefined ? {} : { title: name }),
    ...(description === undefined ? {} : { description }),
  })),
});
const several = (title, ...entries) => ({
  type: "array",
  title,
  items: { anyOf: entries.map(([value, name]) => ({ const: value, title: name })) },
});
const other = { type: "string", title: "Other", description: "Optional free-form answer" };
const target = choice("Which target?", ["1", "staging"], ["2", "production"]);
const stages = several("Which stages?", ["1", "Types"], ["2", "Unit"], ["3", "Fuzz"]);
const ship = choice("Ship it?", ["1", "Yes"]);

const forms = [
  { q1: target, q1_other: other, q10: ship, q10_other: other, q2: stages, q2_other: other },
  { q1: target, q1_other: other },
  { q1: stages, q1_other: other, q2: target, q2_other: other },
  { q1: choice("Twins", ["1", "Same"], ["2", "Same"], ["3", "Same (1)"]), q1_other: other },
  { q1: choice("Bare", ["1"], [" "], ["3", "  ", " the third "]), q1_other: other },
  { q1: { ...target, description: "Said beside it" }, q1_other: other },
  { q1: { ...target, title: "  " }, q1_other: other },
  { q1: { ...stages, minItems: 1 }, q1_other: other, q2: target, q2_other: other },
  { q1: target },
  { q2: stages },
  { target, note: { type: "string", title: "Note" } },
  { q1: target, q1_other: other, note: { type: "string", title: "Note" } },
  { q1: { type: "boolean", title: "Sure?" } },
  {},
];
const attached = 'Attached file "spec.txt": "/tmp/spec.txt"';
const picture = 'Attached image "a \\"b\\".png": "/tmp/a.png" (text extracted to: "/tmp/a.txt")';
const given = [
  {},
  { q1: "staging" },
  { q1: "production", q2: ["Types", "Fuzz"], q10: "Yes" },
  { q1: "Use canary", q2: "Only integration" },
  { q1: "2", q2: ["1", "3"] },
  { q2: ["Types", "Fuzz", attached] },
  { q2: ["Types", "Types", ""] },
  { q2: [] },
  { q2: "" },
  { q1: `staging\n\n${attached}` },
  { q1: `production\n\n${attached}\n${picture}` },
  { q1: `production\n\n${attached}\nand more` },
  { q1: "staging\n\n" },
  { q1: "" },
  { q1: ["staging"] },
  { q1: 1 },
  { q1: "Same (2)", q2: "Same" },
  { q1: "Same (1)" },
  { q1: "Types" },
  { q1: ["Types", "Unit"], q2: "production" },
  { target: "staging", note: "n" },
  { q1: "staging", note: "n" },
  { q1: true },
];
const elicit = (properties, required) => ({
  sessionId: "s",
  mode: "form",
  message: "The agent has questions.",
  requestedSchema: { type: "object", properties, ...(required ? { required } : {}) },
});
const requests = [
  ...forms.map((properties) => elicit(properties)),
  ...forms.map((properties) => elicit(properties, Object.keys(properties).filter((id) => !id.endsWith("_other")))),
  elicit({ q1: target, q1_other: other }, ["q1_other"]),
  elicit({ q1: stages, q1_other: other }, ["q1", "q1_other"]),
  { sessionId: "s", mode: "url", url: "https://example.invalid", elicitationId: "e", message: "m" },
];
const elicitations = requests.map((request) => {
  const form = Protocol.extractAntigravityElicitationForm(request);
  return {
    request,
    questions: form?.questions ?? null,
    answers: form === undefined ? [] : given.map((answers) => ({ answers, response: form.respond(answers) })),
  };
});

fs.writeFileSync(
  path.join(crate, "tests/fixtures/questions.json"),
  `${JSON.stringify({ permissions, approvals, elicitations })}\n`,
);

// What the two scripts below put to upstream: answers to `session/new`, command
// lists and ways to sign in, chosen for the rules that treat them specially.

const choice = (value, name = value, description) =>
  description === undefined ? { value, name } : { value, name, description };
const select = (id, currentValue, options, more = {}) => ({
  id,
  name: more.name ?? id,
  type: "select",
  currentValue,
  options,
  ...more,
});
const many = (count, prefix) =>
  Array.from({ length: count }, (_, index) => choice(`${prefix}${index}`));

export const sessions = {
  nothing: {},
  "models state": {
    models: {
      currentModelId: "b",
      availableModels: [
        { modelId: "a", name: " A " },
        { modelId: "b", name: "" },
        { modelId: "a", name: "again" },
        { modelId: " padded ", name: "Padded" },
        { modelId: "", name: "Empty" },
      ],
    },
  },
  "model select beside models state": {
    configOptions: [
      select("model", "fast", [choice("fast", "Fast"), choice("slow", "Slow", " d ")], {
        category: "model",
      }),
    ],
    models: { currentModelId: "other", availableModels: [{ modelId: "other", name: "Other" }] },
  },
  "grouped model select": {
    configOptions: [
      select(
        "m",
        "g2",
        [
          { group: "one", name: "One", options: [choice("g1"), choice("g2")] },
          { group: "two", name: "Two", options: [choice("g3")] },
        ],
        { category: "model" },
      ),
    ],
  },
  "current model not listed": {
    configOptions: [select("model", "gone", [choice("x")], { category: "model" })],
  },
  "options of every kind": {
    configOptions: [
      select("model", "a", [choice("a"), choice("b")], { category: "model" }),
      select("effort", "high", [choice("low", "Low"), choice("high", "High")], {
        category: "thought_level",
        name: "Effort",
        description: "  how hard  ",
      }),
      select("context", "1m", [choice("200k"), choice("1m")], { category: "model_config" }),
      { id: "web", name: "Web", type: "boolean", currentValue: true },
      { id: "yolo", name: "", type: "boolean", currentValue: false, category: "mode" },
      select("collab", "a", [choice("a")], { category: "collaboration_mode" }),
      select("web", "x", [choice("x")]),
      select(" spaced", "x", [choice("x")]),
      select("nothing", "x", []),
      select("odd", "", [choice("", "Automatic"), choice("_t3/empty"), choice(" no "), choice("a"), choice("a", "again")]),
      select("unnamed", "missing", [choice("v", "  ")]),
    ],
  },
  "too many choices": {
    configOptions: [select("big", "c70", many(80, "c"))],
  },
  "too many options": {
    configOptions: Array.from({ length: 20 }, (_, index) =>
      select(`o${index}`, "a", [choice("a")]),
    ),
  },
  modes: {
    modes: {
      currentModeId: "ask",
      availableModes: [
        { id: "ask", name: "Ask", description: " asks " },
        { id: "code", name: "Code" },
        { id: "", name: "Nameless" },
      ],
    },
  },
  "one mode": {
    modes: { currentModeId: "ask", availableModes: [{ id: "ask", name: "Ask" }] },
  },
  "modes without a current one": {
    modes: { currentModeId: " ", availableModes: [{ id: "ask", name: "Ask" }] },
  },
  "modes that an option repeats": {
    configOptions: [
      select("thinking", "a", [choice("a"), choice("b")], { category: "thinking" }),
    ],
    modes: {
      currentModeId: "a",
      availableModes: [
        { id: "a", name: "A" },
        { id: "b", name: "B" },
      ],
    },
  },
  "a mode option": {
    configOptions: [
      select("approval", "plan", [choice("plan", "Plan"), choice("act", "Act")], {
        category: "mode",
      }),
    ],
    modes: {
      currentModeId: "x",
      availableModes: [
        { id: "x", name: "X" },
        { id: "y", name: "Y" },
      ],
    },
  },
  "reasoning levels per model": {
    configOptions: [
      select("effort", "high", [choice("low"), choice("high")], { category: "thought_level" }),
    ],
    models: {
      currentModelId: "a",
      availableModels: [
        { modelId: "a", name: "A" },
        { modelId: "b", name: "B", _meta: { supportsReasoningEffort: false } },
        {
          modelId: "c",
          name: "C",
          _meta: {
            reasoningEffort: "max",
            reasoningEfforts: [{ value: "max", label: "Most" }, { value: "min" }, "odd"],
          },
        },
        { modelId: "d", name: "D", _meta: { reasoningEfforts: [] } },
        { modelId: "e", name: "E", _meta: { other: true } },
      ],
    },
  },
};

export const commands = {
  none: [],
  mixed: [
    { name: "init", description: " Set up ", input: { hint: " what " } },
    { name: "Init", description: "again" },
    { name: "$build", description: "a skill" },
    { name: "$", description: "no name" },
    { name: "review", description: "", _meta: { "cognition.ai/category": "Skills" } },
    { name: " spaced ", description: "" },
    { name: "a b/c?", description: "" },
    { name: "$a b/c?", description: "" },
    { name: "x".repeat(129), description: "" },
  ],
};

export const methods = {
  none: [],
  mixed: [
    { id: "agent", name: " Agent sign-in ", description: "  " },
    { id: "term", name: "", type: "terminal", args: ["login", "it's"], env: { A: "b c" } },
    {
      id: "env",
      name: "Key",
      type: "env_var",
      description: "a key",
      vars: [{ name: "API_KEY" }, { name: " bad " }],
      link: "https://example.com/keys?a=1",
    },
    { id: "file", name: "F", type: "env_var", vars: [], link: "file:///etc/passwd" },
    { id: " spaced ", name: "Skipped" },
  ],
};
export const spawn = { command: "/opt/my agent/bin", args: ["--acp", "a=b"] };

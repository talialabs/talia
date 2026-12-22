// `projects.searchEntries` over trees/recent.json, once the engine has read
// git: changed, new and recently committed files rank higher.

const at = (query, extra = {}) => ({ cwd: "<root>/recent", query, limit: 30, ...extra });

export const recentCases = [
  ...["", "ts", "a", "o", "src", "spec", "golf", "india", "foxtrot"].map((query) => [
    `query ${query}`,
    at(query),
  ]),
  ["files", at("", { kind: "file" })],
  ["files with o", at("o", { kind: "file" })],
];

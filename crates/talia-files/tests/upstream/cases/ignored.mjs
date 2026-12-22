// `projects.listIgnoredFiles` over trees/find.json.

const at = (query, cwd = "<root>/find") => (query === undefined ? { cwd } : { cwd, query });

export const ignoredCases = [
  ["all, the first of many", at()],
  ["env", at("env")],
  ["whatever the case", at("ENV")],
  ["logs", at(".log")],
  ["secrets", at("secret")],
  ["nothing", at("zzz")],
  ["a folder's", at("big/entry-10")],
  ["a subfolder of the repository", at("", "<root>/find/apps")],
  ["a plain folder", at(undefined, "<root>/plain")],
  ["a missing folder", at("", "<root>/nowhere")],
  ["a file as the folder", at("", "<root>/plain/alpha.txt")],
];

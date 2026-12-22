import { below, chance, pick } from "../harness.mjs";
import { links } from "../modules.mjs";

const pieces = [
  "a", "Look at", " ", "  ", "\t", "\n", "\u00a0", "[", "]", "\\", "*", "_", "`", "~", "<", ">", "&", "|", "$", "(", ")",
  "C:", "c:\\", "D:/", "C:\\Users\\", "xC:\\", "_C:", "é", "👨‍👩‍👧‍👦", ":", "/", ".", "\u0007",
];
const text = (max) => Array.from({ length: below(max) }, () => pick(pieces)).join("");
const ids = ["thread:1", "environment-1", "a/b", "with space", "t(1)", "a%2Fb", "it's.~!*", "a<b", "a\\b", "\u0007"];

export default (g) => {
  for (let index = 0; index < 160; index++) {
    const plain = chance(0.7);
    const args = {
      environmentId: plain ? "environment-1" : pick(ids),
      threadId: plain ? "thread:1" : pick(ids),
      title: text(9),
    };
    g.add("format_thread_link", null, args, links.formatThreadLink(args, args.title));
  }
};

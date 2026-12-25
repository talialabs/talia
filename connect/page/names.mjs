// Upstream's names and what ours are in their place. rename.mjs applies this to the built page, and
// translations.mjs to the English of a message, to find its translations again.
import { isBlob, isProgram } from "./files.mjs";

const SITE = "https://talialabs.dev";

// Left as upstream has them, in every language.
// The name under which a linked machine is entered: upstream's server and talia's write the same.
const KEPT_PHRASE = /(T3 Code · …)/;
// The default branch prefix is "t3": the sentence that shows it says what is so.
const KEPT_STRING = /t3\/add-search/;

// The path of an icon reads as letters and numbers, "T3" among them.
const isDrawing = (text) => /^[MmZzLlHhVvCcSsQqTtAaEe0-9.,+\-\s]{12,}$/.test(text);
const readsAsWords = (text) => /\s|[^\x00-\x7f]|`/.test(text) && text !== "t3";

export function renamer(pageAddress) {
  const PAGE = new URL(pageAddress).origin;

  // `where`: "words" is every string and every page file; "command" is a string that reads as a
  // sentence or a command; "code" is the JavaScript itself, for the few names that stand alone.
  const rules = [
    // Addresses. Longer before shorter.
    ["words", /https:\/\/app\.t3\.codes/g, PAGE],
    ["words", /https:\/\/t3\.codes\/schema\//g, `${SITE}/schema/`],
    ["words", /https:\/\/t3\.codes(\/download)?/g, SITE],
    ["words", /https:\/\/t3\.chat/g, SITE],
    ["words", /(?<![\w/.-])t3\.(?:chat|codes)(?![\w.-]*\w)/g, "talialabs.dev"],
    ["words", /(?:pingdotgg|t3tools(?:\/platform)?)\/t3code/g, "talialabs/talia"],

    // The colour theme that carries the name of their other product. Its id stays: it is stored.
    ["code", /(id:([`"'])t3-chat\2,label:([`"']))T3 Chat(?=\3)/g, "$1Rose"],

    // Names.
    ["words", /T3%20Code/g, "Talia"],
    ["words", /T3([ \u00a0-])Connect/g, "Talia$1Connect"],
    // Only read where the machine limit is looked up fails: a plan has no other name here.
    ["words", /T3([ \u00a0-])Chat/g, "Talia$1Plan"],
    ["words", /T3[ \u00a0-]Code/g, "Talia"],
    // Not where it is a name in code, as in a workflow's `= T3;`, or a marker that agents write.
    ["words", /(?<![A-Za-z0-9_])(?<!= )T3(?![A-Za-z0-9_;([]|\.[A-Za-z_]|-INSIGHT)/g, "Talia"],

    // The command. `npx t3` and `t3@<version>` are how their npm package is named; talia is not one.
    ["words", /npx t3 /g, "talia "],
    ["words", /(?<![A-Za-z0-9_])t3@/g, "Talia "],
    ["command", /(?<![\w.\-/:@$+|])t3(?![\w/+:|([]|\.[A-Za-z]|-[a-z0-9(])(?!\s*\d)/g, "talia"],

    // Names in examples that a person reads or copies.
    ["words", /t3\/mobile-workflows/g, "talia/mobile-workflows"],
    ["words", /(\.git )t3code-pr-/g, "$1talia-pr-"],
    ["words", /(?<![\w.\-/:@$+|])t3-(?=Befehl|kommando)/g, "talia-"],
    ["words", /(?<=mcp_servers[^\n]{0,80})(?<![\w.-])t3code(?![\w-])/g, "talia"],
    ["words", /(?<![\w./:-])t3code(?![\w.:-])(?=[^\n]{0,80}mcp_servers)/g, "talia"],
    // What the app writes to the browser's console, and the address of a page about connecting.
    ["words", /\[t3-([a-z-]+)\]/g, "[talia-$1]"],
    ["words", /t3-connect-(troubleshooting|address)/g, "talia-connect-$1"],
    ["words", /but-t3-code-/g, "but-talia-"],
    ["words", /codex-t3/g, "codex-talia"],
    ["words", /\.t3\/sparse-checkout/g, ".talia/sparse-checkout"],
    // The name under which another app is told to add this one.
    ["words", /(mcp (?:add|login)(?: --[\w-]+(?: \S+)?)* )t3-?code\b/g, "$1talia"],
    // An example of how to name branches, with the name of one of their people.
    ["words", /(?<![A-Za-z])julius\//g, "feature/"],

    // A word that stands alone in a piece of code, inside a sentence and in its translations.
    ["code", /(\(([`"'])code\2,\{className:([`"'])font-mono\3,children:([`"']))t3(?=\4)/g, "$1talia"],
    ["code", /(t:([`"'])code\2,i:\d+,c:([`"']))t3(?=\3)/g, "$1talia"],

    // Last, after the names are replaced: patches/04 writes this where upstream's address has to
    // stay, so that links to threads copied out of upstream's app still open.
    ["words", /https:\/\/app\.upstream\.invalid/g, "https://app.t3.codes"],
  ];

  const hits = rules.map(() => 0);

  function apply(text, wanted) {
    rules.forEach(([where, from, to], rule) => {
      if (!wanted(where)) return;
      text = text.replace(from, (...found) => {
        hits[rule] += 1;
        // Expand $1 by hand, so that the hit is counted.
        return to.replace(/\$(\d)/g, (_, group) => found[Number(group)] ?? "");
      });
    });
    return text;
  }

  const replace = (text, wanted) =>
    text
      .split(KEPT_PHRASE)
      .map((part, index) => (index % 2 ? part : apply(part, wanted)))
      .join("");

  /** The inside of a string of a script, or the English of a message. */
  function renameString(text) {
    if (isBlob(text) || isDrawing(text) || isProgram(text) || KEPT_STRING.test(text)) return text;
    return replace(text, (where) => where === "words" || (where === "command" && readsAsWords(text)));
  }

  return {
    replace,
    renameString,
    hits: () => hits.reduce((a, b) => a + b, 0),
    dead: () => rules.filter((_, rule) => hits[rule] === 0).map(([, from]) => from),
  };
}

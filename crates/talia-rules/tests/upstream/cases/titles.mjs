import { below, chance, pick } from "../harness.mjs";
import { orchestrator as o, placeholder, subagents } from "../modules.mjs";

const pieces = [
  "a", "B", " ", "  ", "thread", " thread ", "1", "42", "١", "é", "e\u0301", "👨‍👩‍👧‍👦", "🇺🇸",
  "\r\n", "\n", "\t", "\u00a0", "\ufeff", "\u0085", "한", "က", "ါ", "/", ".", "क्षि",
];
const text = (max) => Array.from({ length: below(max) }, () => pick(pieces)).join("");

export default (g, scenarios) => {
  g.each(scenarios, "has_title_set_before_first_message", (r) =>
    [undefined, r.thread.title, `  ${r.thread.title} `, "something else"].map((seed) => [
      { titleSeed: seed ?? null },
      o.hasTitleSetBeforeFirstMessage(r.thread, seed),
    ]),
  );
  for (let index = 0; index < 120; index++) {
    const number = chance(0.6) ? `${below(120)}` : text(3);
    const title = chance(0.5) ? `${text(5)} thread ${number}` : text(8);
    g.add("is_placeholder_thread_title", null, { title }, placeholder.isPlaceholderThreadTitle(title));
    g.add(
      "placeholder_thread_title",
      null,
      { parentTitle: title, index },
      placeholder.placeholderThreadTitle(title, index),
    );
    const input = {
      parentTitle: text(4),
      title: chance(0.3) ? null : text(chance(0.5) ? 90 : 4),
      prompt: chance(0.2) ? "  " : text(120),
      ordinal: below(9),
    };
    g.add("subagent_thread_title", null, input, subagents.subagentThreadTitle(input));
  }
};

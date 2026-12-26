// Says on the page what works, so that a picture of it is the proof (native/scripts/mac-run).
import { words } from "./words.js";

const say = (what, works) => {
  const line = document.createElement("li");
  line.className = works ? "yes" : "no";
  line.textContent = what;
  document.getElementById("can").append(line);
};
const tries = async (what, does) => {
  try {
    say(what, await does());
  } catch (error) {
    say(`${what}: ${error.message}`, false);
  }
};

say(words, true);
await tries("reads a file beside it", async () => (await (await fetch("words.js")).text()).includes("words"));
// The server gives a page only the kinds of files that pages are made of.
await tries("is given no data files", async () => (await fetch("data.json")).status === 404);
await tries("keeps something while it is open", () => (localStorage.setItem("a", "b"), localStorage.getItem("a") === "b"));
await tries("draws in three dimensions", () => {
  const gl = document.getElementById("sea").getContext("webgl");
  gl.clearColor(0.05, 0.45, 0.65, 1);
  gl.clear(gl.COLOR_BUFFER_BIT);
  return gl.getError() === 0;
});
await tries("gets a script from the internet", async () => (await import("https://esm.sh/ms@2.1.3")).default("2 days") === 172800000);
await tries("gets nothing above its folder", async () => !(await fetch("../run.mp4")).ok);
await tries("gets nothing else of talia", async () => !(await fetch("/api/auth/session")).ok);
say("has done all this", true);

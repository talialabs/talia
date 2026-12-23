// Stands for the native binding, `transcribe-cpp`: the host and upstream's
// worker run as they are, under the real Node.js, and only the library is
// made up. A model says what it hears, and what its file says of itself.
import { readFileSync } from "node:fs";

// The devices of a test that has some, in a file beside this one. The upstream
// recording reads it too (tests/upstream/record-devices.mjs).
export const getAvailableBackends = () => {
  try {
    return JSON.parse(readFileSync(new URL("devices.json", import.meta.url), "utf8"));
  } catch {
    return [];
  }
};

export const TranscribeModel = {
  async load(path, place) {
    const script = readFileSync(path, "utf8");
    const backend = place.backend === "cpu" ? "cpu" : "made-up-gpu";
    return {
      backend,
      // A model that says texts has a second language.
      capabilities: {
        languages: script.startsWith("{") ? ["en", "de"] : ["en"],
        supportsStreaming: script.includes("streams"),
        maxAudioMs: 0,
      },
      supports: (feature) => feature === "long_form",
      accepts: () => false,
      createSession: () => ({
        async run(pcm, options) {
          if (script.includes("names its library"))
            return { text: process.env.TRANSCRIBE_LIBRARY ?? "none" };
          // The text for so much audio.
          if (script.startsWith("{")) return { text: JSON.parse(script).texts[pcm.length - 1] };
          if (script.includes("breaks on graphics") && backend !== "cpu")
            throw new Error("the device is lost");
          const stray = Object.keys(process.env).filter((name) => name.startsWith("CARGO")).length;
          return {
            text: `um hello talya, ${pcm.length} samples on ${backend} in ${options.language} by ${process.pid} with ${stray} strays`,
          };
        },
        async stream() {
          let heard = 0;
          return {
            async feed(pcm) {
              heard += pcm.length;
              return { committedChanged: true, tentativeChanged: false };
            },
            async finalize() {},
            reset() {},
            get text() {
              const committed = `um hello talya, ${heard} samples by ${process.pid} live`;
              return { committed, tentative: "", full: committed };
            },
          };
        },
        dispose() {},
      }),
    };
  },
};

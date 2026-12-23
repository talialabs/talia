// Stands for `koffi` with audio.cpp behind it: the host, upstream's binding and
// upstream's worker run as they are, under the real Node.js, and only the C
// library is made up. A model's file says how it behaves, and every call that
// matters is written beside the library, so that two runs can be compared.
// The upstream recording uses this file too (tests/upstream/record-reading.mjs).
const { appendFileSync, readFileSync, writeFileSync } = require("node:fs");
const { basename, dirname, join } = require("node:path");

const load = (libraryPath) => {
  // The engine's folder, from `<folder>/libs/<library>`.
  const folder = dirname(dirname(libraryPath));
  let lastError = "";
  const fail = (message) => {
    lastError = message;
    return 1;
  };
  const note = (model, ...entry) =>
    appendFileSync(
      join(folder, model.aligner ? "align.log" : "speak.log"),
      JSON.stringify(entry) + "\n",
    );

  // What a text sounds like: the same for the same text, louder for some
  // characters than for others, and past full scale for a capital.
  const sound = (model, text) => {
    const per = model.perCharacter ?? 480;
    const channels = model.channels ?? 1;
    const samples = new Float32Array(text.length * per * channels);
    for (let at = 0; at < text.length; at++) {
      const code = text.charCodeAt(at);
      const loud = text[at] >= "A" && text[at] <= "Z" ? 1.5 : (code % 16) / 20;
      for (let index = 0; index < per * channels; index++)
        samples[at * per * channels + index] = (index % 8 < 4 ? 1 : -1) * loud;
    }
    return { samples, rate: model.rate ?? 24000, channels };
  };
  const refusal = (model, text) => {
    if (text.includes("§")) return `no entry for codepoint ${"§".codePointAt(0)}`;
    if (model.limit && text.length > model.limit) return `input exceeds ${model.limit} symbols`;
    if (text.includes("Explode")) return "the made-up engine broke";
    return undefined;
  };
  // A streaming model gives a sentence in two halves; "forever" never ends.
  const chunks = (model, text) => {
    const refused = refusal(model, text);
    if (refused) return refused;
    if (text.includes("forever")) return "forever";
    const half = Math.ceil(text.length / 2);
    return [text.slice(0, half), text.slice(half)].filter(Boolean).map((part) => sound(model, part));
  };

  const functions = {
    audiocpp_abi_version: () => 0,
    audiocpp_build_version: () => "made-up",
    audiocpp_last_error: () => lastError,
    audiocpp_status_string: () => "error",
    audiocpp_registry_create: (_path, out) => ((out[0] = {}), 0),
    audiocpp_registry_free: () => {},
    audiocpp_model_load: (_registry, path, _config, _options, out) => {
      const model = JSON.parse(readFileSync(path, "utf8"));
      model.name = basename(path);
      const variables = Object.keys(process.env);
      note(model, "load", model.name, {
        espeak: process.env.AUDIOCPP_ESPEAK_DATA && basename(process.env.AUDIOCPP_ESPEAK_DATA),
        strays: variables.filter((name) => name.startsWith("CARGO")).length,
      });
      out[0] = model;
      return 0;
    },
    audiocpp_model_free: (model) => note(model, "free", model.name),
    audiocpp_model_family: () => "made-up",
    audiocpp_model_supports: (model, task, mode) =>
      task === "align" ? (model.aligner ? 1 : 0) : mode === "streaming" && model.offline ? 0 : 1,
    audiocpp_model_language_count: (model) => (model.languages ?? []).length,
    audiocpp_model_language: (model, index, out) => ((out[0] = model.languages[index]), 0),
    audiocpp_session_create: (model, task, mode, config, _options, out) => {
      note(model, "session", task, mode, config.backend);
      if (model.cpuOnly && config.backend !== "cpu") return fail("no such device");
      out[0] = { model };
      return 0;
    },
    audiocpp_session_free: () => {},
    audiocpp_request_create: () => ({ options: [] }),
    audiocpp_request_free: () => {},
    audiocpp_request_set_text: (request, text, language) => {
      request.text = text;
      request.language = language;
      return 0;
    },
    audiocpp_request_set_option: (request, key, value) => {
      // A file is named by its name: the folders differ.
      request.options.push([key, value.includes("/") ? basename(value) : value]);
      return 0;
    },
    audiocpp_request_set_audio: (request, samples, frames, rate, channels) => {
      request.audio = { samples, frames: Number(frames), rate, channels };
      return 0;
    },
    audiocpp_request_set_voice_audio: (request, samples, frames, rate, channels) => {
      request.voice = [Number(frames), rate, channels, samples[0], samples.at(-1)];
      return 0;
    },
    audiocpp_session_run: (session, request, out) => {
      const { model } = session;
      if (model.aligner) {
        const { audio, text, language, options } = request;
        note(model, "align", text, language, options, audio.frames, audio.rate, audio.samples[0]);
        if (model.broken) return fail("the made-up aligner broke");
        // A native call that takes long, and says which process is in it.
        if (/stall/i.test(text)) {
          writeFileSync(join(folder, "align.pid"), String(process.pid));
          Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 20_000);
        }
        // Each word an equal share of the audio, with a gap at both ends.
        const words = text.split(" ");
        const share = Math.floor(audio.frames / words.length);
        out[0] = {
          words: words.map((word, at) => [word, at * share + 100, (at + 1) * share - 100]),
        };
        return 0;
      }
      note(model, "speak", request.text, request.language, request.options, request.voice);
      const made = chunks(model, request.text);
      if (typeof made === "string") return fail(made);
      const whole = sound(model, request.text);
      out[0] = { audio: whole };
      return 0;
    },
    audiocpp_result_free: () => {},
    audiocpp_stream_start: (session, request) => {
      note(session.model, "speak", request.text, request.language, request.options, request.voice);
      const made = chunks(session.model, request.text);
      if (typeof made === "string" && made !== "forever") return fail(made);
      session.left = made;
      return 0;
    },
    audiocpp_stream_next_event: (session, out) => {
      if (session.left === "forever") out[0] = { audio: sound(session.model, "more. ") };
      else out[0] = session.left?.length ? { audio: session.left.shift() } : null;
      return 0;
    },
    audiocpp_stream_reset: (session) => ((session.left = undefined), 0),
    audiocpp_event_free: () => {},
    audiocpp_event_as_result: (event) => event,
    audiocpp_result_named_audio_count: () => 0,
    audiocpp_result_named_audio: () => 1,
    audiocpp_result_audio: (result, samples, frames, rate, channels) => {
      samples[0] = result.audio.samples;
      frames[0] = result.audio.samples.length / result.audio.channels;
      rate[0] = result.audio.rate;
      channels[0] = result.audio.channels;
      return 0;
    },
    audiocpp_result_word_count: (result) => result.words.length,
    audiocpp_result_word: (result, index, word, start, end) => {
      [word[0], start[0], end[0]] = result.words[index];
      return 0;
    },
  };
  return {
    func: (name) => {
      if (!functions[name]) throw new Error(`the made-up library has no ${name}`);
      return functions[name];
    },
  };
};

module.exports = {
  load,
  pointer: (type) => type,
  opaque: () => "opaque",
  struct: (fields) => fields,
  out: (type) => type,
  array: (type, length) => ({ type, length }),
  decode: (samples, { length }) => samples.slice(0, length),
};

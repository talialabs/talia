// The steps of record.mjs that reach a provider: what upstream sends each one,
// and what it makes of the answer. No key here is a real one.

const KEYS = {
  openai: "sk-test-openai-key",
  xai: "xai-test-key",
  openrouter: "sk-or-test-key",
  elevenlabs: "el-test-key",
};

const OPENAI = "/api.openai.com/v1/audio/transcriptions";
const XAI = "/api.x.ai/v1/stt";
const OPENROUTER = "/openrouter.ai/api/v1/audio/transcriptions";
const ELEVENLABS = "/api.elevenlabs.io/v1/speech-to-text";

/** Little-endian float32 samples. */
const floats = (...samples) => new Uint8Array(new Float32Array(samples).buffer);
const M4A = Buffer.concat([Buffer.from([0, 0, 0, 24]), Buffer.from("ftypM4A "), Buffer.alloc(12)]);

/** `count` MPEG-1 layer III frames of 64 kbit/s at 44.1 kHz, each 208 bytes of silence. */
const frames = (count, mark) =>
  Buffer.concat(
    Array.from({ length: count }, (_, index) => {
      const frame = Buffer.alloc(208);
      frame.set([0xff, 0xfb, 0x50, 0xc4, mark + index]);
      return frame;
    }),
  );
/** A tenth of a second of a square wave at 24 kHz, as 16-bit PCM. */
const pcm = () => {
  const bytes = Buffer.alloc(4800);
  for (let index = 0; index < 2400; index += 1)
    bytes.writeInt16LE(index % 100 < 50 ? 8000 : -8000, index * 2);
  return bytes;
};

export function cloud({ json, binary, upload, OPTIONS, SYNTHESIS }) {
  const cloudSteps = [];
  const post = (name, path, body, fake) =>
    cloudSteps.push({ name, method: "POST", path, ...body, ...(fake ? { fake } : {}) });
  const get = (name, path, fake) =>
    cloudSteps.push({ name, method: "GET", path, ...(fake ? { fake } : {}) });

  for (const [provider, key] of Object.entries(KEYS))
    post(`key of ${provider}`, `/api/voice/cloud/${provider}/key`, json({ key }));

  const transcribe = (name, provider, options, audio, fake, flag = 0, query = "") =>
    post(
      name,
      `/api/voice/cloud/${provider}/transcribe${query}`,
      binary(upload({ ...OPTIONS, ...options }, audio, flag)),
      fake,
    );
  const text = (value) => ({ body: { text: value } });
  const SAMPLES = floats(0, 0.5, -0.5, 1, -1, 0.25);
  const DICTIONARY = [{ term: "talia", aliases: ["tahlia", "Ta Lia"] }];
  const FILLED = {
    speechLanguage: "de",
    speechCustomWords: DICTIONARY,
    speechHints: ["Proj<x>", "Side", "talia"],
    speechCorrectionWord: "scratch that",
    speechSilenceFiltering: false,
  };
  const HEARD = "Tahlia,  uh, scratch that ähm, Ta Lia’s Umm. um\n ahm ok ";
  transcribe("openai plain", "openai", {}, SAMPLES, { [OPENAI]: text("  um, hello  world ") });
  transcribe("openai with words", "openai", FILLED, SAMPLES, { [OPENAI]: text(HEARD) });
  transcribe(
    "xai with words",
    "xai",
    { ...FILLED, speechLanguage: "fr", speechRemoveFillerWords: false, speechCorrectionWord: undefined },
    new Uint8Array([0, 0, 255, 127, 0, 128]),
    { [XAI]: text(HEARD) },
    0x80000000,
  );
  transcribe("xai plain", "xai", {}, SAMPLES, { [XAI]: text("euh hmm yes") });
  transcribe("xai with a cue", "xai", { speechCorrectionWord: "no" }, SAMPLES, { [XAI]: text("uh no um") });
  const model = (id) => `?model=${encodeURIComponent(id)}`;
  const WHISPER = model("openai/whisper-large-v3-turbo");
  transcribe("openrouter plain", "openrouter", {}, SAMPLES, { [OPENROUTER]: text("hi") }, 0, WHISPER);
  transcribe(
    "openrouter in Spanish",
    "openrouter",
    { speechLanguage: "es" },
    SAMPLES,
    { [OPENROUTER]: text("um hola") },
    0,
    model("google/chirp-3"),
  );
  transcribe("openrouter unknown model", "openrouter", {}, SAMPLES, {}, 0, model("nobody/nothing"));
  transcribe("openrouter without a model", "openrouter", {}, SAMPLES, {});
  transcribe("openrouter auto", "openrouter", {}, SAMPLES, {}, 0, model("openrouter/auto"));
  transcribe(
    "elevenlabs with words",
    "elevenlabs",
    {
      speechLanguage: "ja",
      speechCustomWords: [{ term: "one two three four five six", aliases: [] }],
      speechHints: ["Side", "a b c d e"],
    },
    SAMPLES,
    { [ELEVENLABS]: text("ok") },
  );
  transcribe("elevenlabs plain", "elevenlabs", {}, SAMPLES, { [ELEVENLABS]: text("ok") });
  transcribe(
    "elevenlabs with runs of spaces",
    "elevenlabs",
    { speechCustomWords: [{ term: "one  two  three  four  five", aliases: [] }] },
    SAMPLES,
    { [ELEVENLABS]: text("ok") },
  );
  transcribe("openai m4a", "openai", {}, M4A, { [OPENAI]: text("m4a") }, 0x40000000);
  transcribe("openrouter m4a", "openrouter", {}, M4A, { [OPENROUTER]: text("m4a") }, 0x40000000, WHISPER);
  transcribe("openai false m4a", "openai", {}, new Uint8Array(32), {}, 0x40000000);
  transcribe("openai short float", "openai", {}, new Uint8Array(6), {});
  transcribe("openai loud float", "openai", {}, floats(0, 2), {});
  for (const status of [302, 400, 401, 402, 403, 404, 429, 500])
    transcribe(`openai answers ${status}`, "openai", {}, SAMPLES, {
      [OPENAI]: { status, body: { error: "no" }, headers: status === 302 ? { location: "/elsewhere" } : {} },
    });
  transcribe("openai answers nonsense", "openai", {}, SAMPLES, { [OPENAI]: { body: { words: [] } } });
  transcribe("openrouter answers 404", "openrouter", {}, SAMPLES, { [OPENROUTER]: { status: 404, body: {} } }, 0, WHISPER);

  // Catalogs for reading aloud.
  const XAI_VOICES = "/api.x.ai/v1/tts/voices";
  const EL_MODELS = "/api.elevenlabs.io/v1/models";
  const EL_VOICES = "/api.elevenlabs.io/v2/voices?page_size=100";
  get("xai catalog refused", "/api/voice/synthesis/xai/models", { [XAI_VOICES]: { status: 401, body: {} } });
  get("xai catalog", "/api/voice/synthesis/xai/models", {
    [XAI_VOICES]: { body: { voices: [{ voice_id: "eve" }, { voice_id: "ara" }] } },
  });
  get("elevenlabs catalog busy", "/api/voice/synthesis/elevenlabs/models", {
    [EL_MODELS]: { status: 429, body: {} },
    [EL_VOICES]: { status: 429, body: {} },
  });
  get("elevenlabs catalog", "/api/voice/synthesis/elevenlabs/models", {
    [EL_MODELS]: {
      body: [
        { model_id: "eleven_multilingual_v2", name: "Multilingual v2" },
        { model_id: "eleven_english_sts", can_do_text_to_speech: false },
        { model_id: "eleven_v4", name: "" },
      ],
    },
    [EL_VOICES]: { body: { voices: [{ voice_id: "v1", name: "George" }, { voice_id: "v2", name: "Aria" }] } },
  });
  get("openrouter catalog", "/api/voice/synthesis/openrouter/models");

  // Reading aloud.
  const stream = (name, provider, request, fake) =>
    post(name, `/api/voice/synthesis/${provider}/stream`, json({ ...SYNTHESIS, ...request }), fake);
  const timings = (name, request) =>
    post(name, "/api/voice/synthesis/timings", json({ token: "<token>", after: 0, ...request }));
  const audio = (name, query = "", fake) =>
    get(name, `/api/voice/synthesis/audio?token=<token>${query}`, fake);
  const XAI_TTS = "/api.x.ai/v1/tts";
  const EL_TTS = "/api.elevenlabs.io/v1/text-to-speech/JBFqnCBsd6RMkjVDRZzb/stream/with-timestamps?output_format=mp3_44100_64";
  const OR_TTS = "/openrouter.ai/api/v1/audio/speech";
  const sound = { base64: pcm().toString("base64"), type: "audio/pcm" };

  stream("xai reads", "xai", { text: "Hello there.", speed: 1.2 }, { [XAI_TTS]: sound });
  audio("xai audio");
  timings("xai timings", { levelsAfter: 0 });
  stream("xai limited", "xai", {}, { [XAI_TTS]: { status: 429, body: {} } });
  stream("xai refused", "xai", {}, { [XAI_TTS]: { status: 403, body: {} } });
  stream("xai silent", "xai", {}, { [XAI_TTS]: { base64: "", type: "audio/pcm" } });

  const line = (bytes, text, from) =>
    JSON.stringify({
      audio_base64: bytes.toString("base64"),
      alignment: {
        characters: [...text],
        character_start_times_seconds: [...text].map((_, index) => from + index / 100),
        character_end_times_seconds: [...text].map((_, index) => from + (index + 1) / 100),
      },
    });
  const ndjson = {
    type: "application/x-ndjson",
    body: `${line(frames(3, 1), "Hi 😀 ", 0)}\n\n${line(frames(3, 4), "there.", 0.06)}\n{"audio_base64":null}\n`,
  };
  stream("elevenlabs reads", "elevenlabs", { text: "Hi 😀 there." }, { [EL_TTS]: ndjson });
  audio("elevenlabs audio");
  timings("elevenlabs timings");
  timings("elevenlabs timings after one", { after: 1 });
  audio("elevenlabs audio from a time", "&at=0.06");
  audio("elevenlabs audio from past its end", "&at=60");
  stream("elevenlabs from a word", "elevenlabs", { text: "Hi 😀 there.", from: 6 }, { [EL_TTS]: ndjson });
  audio("elevenlabs audio from the word");
  timings("elevenlabs timings from the word");

  const mpeg = { base64: frames(4, 9).toString("base64"), type: "audio/mpeg" };
  stream("openrouter reads", "openrouter", { model: "qwen/qwen-audio-3.0-tts-flash" }, { [OR_TTS]: mpeg });
  audio("openrouter audio");
  timings("openrouter timings");
  stream("openrouter reads PCM", "openrouter", { model: "openai/gpt-4o-mini-tts" }, {
    [OR_TTS]: { ...sound, type: "audio/pcm;rate=24000;channels=1" },
  });
  timings("openrouter PCM timings");
  const long = `${"A sentence to read. ".repeat(60).trim()}\n${"Another one, longer! ".repeat(60).trim()}`;
  stream("a long text", "openrouter", { model: "openai/gpt-4o-mini-tts", voice: "alloy", text: long }, { [OR_TTS]: mpeg });
  // The last piece is asked for while the first plays.
  audio("a long text's audio", "", { [OR_TTS]: mpeg });
  timings("a long text's timings");

  // Signing in to OpenRouter. `<state>` is the last started sign-in's.
  const SIGN_IN = "/api/voice/cloud/openrouter/sign-in";
  const CALLBACK = "/api/voice/cloud/openrouter/callback";
  const EXCHANGE = "/openrouter.ai/api/v1/auth/keys";
  const start = (name, callbackUrl) => post(name, SIGN_IN, json({ callbackUrl }));
  const status = (name) => post(name, `${SIGN_IN}/status`, json({ state: "<state>" }));
  const finish = (name, fake) => post(name, `${SIGN_IN}/code`, json({ state: "<state>", code: "  the-code  " }), fake);
  const callback = (name, query, fake) =>
    cloudSteps.push({ name, method: "GET", path: `${CALLBACK}${query}`, anonymous: true, ...(fake ? { fake } : {}) });
  post("key of openrouter removed", "/api/voice/cloud/openrouter/key", json({ key: null }));
  start("sign in with a callback", `https://talia.example.test${CALLBACK}`);
  status("sign in pending");
  callback("sign in callback without a code", "?state=<state>");
  finish("sign in by a code", { [EXCHANGE]: { body: { key: "sk-or-signed-in" } } });
  status("sign in done");
  get("keys after signing in", "/api/voice/cloud/keys");
  finish("sign in by a used state");
  status("sign in still done");
  start("sign in without a callback", null);
  callback("sign in refused at the callback", "?state=<state>&code=c", { [EXCHANGE]: { status: 403, body: {} } });
  status("sign in was refused");
  start("sign in when openrouter fails", `http://localhost:5173${CALLBACK}`);
  finish("sign in not reached", { [EXCHANGE]: { status: 500, body: {} } });
  status("sign in was not reached");
  start("sign in to the callback", `https://talia.example.test${CALLBACK}`);
  callback("signed in at the callback", "?state=<state>&code=c", { [EXCHANGE]: { body: { key: "sk-or-signed-in" } } });
  start("sign in with a callback elsewhere", `http://talia.example.test${CALLBACK}`);
  start("sign in with a password in the callback", `https://a:b@talia.example.test${CALLBACK}`);
  post("sign in by an empty code", `${SIGN_IN}/code`, json({ state: "<state>", code: "   " }));
  return { cloudSteps };
}

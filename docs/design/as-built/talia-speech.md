# talia-speech

Dictation and reading aloud (`apps/server/src/speech`): the `voice` HTTP routes and `/ws/voice`.

## What exists

- The state of dictation, the model catalog (`catalog.json`, upstream's file) and the local reading
  models, answered as upstream answers them where nothing is installed.
- The settings routes (acceleration, unload timeout, select, remove) and the cloud keys, which are
  written through `talia_kernel::SettingsWriter` into the secret files.
- `/ws/voice`: every start is refused as upstream refuses one that failed.
- Dictation through OpenAI, xAI, OpenRouter or ElevenLabs with the user's key (`cloud/`), with the
  user's spellings and without filler words (`text.rs`), and their catalogs for reading aloud.
- The clean-up of a dictation by a model (`post_process.rs`, `POST /api/voice/post-process`), asked
  through `talia_kernel::TranscriptCleanup`, which `talia-launch` answers with the model of
  `speechPostProcessingModelSelection`. Its prompt and answers are compared with upstream's own
  `SpeechPostProcessing` (`tests/upstream/record-cleanup.mjs`).
- Reading aloud through xAI, OpenRouter or ElevenLabs (`cloud/synthesize.rs`, `streams.rs`,
  `words.rs`): the text in pieces, one stream of MP3 that the player can read again from a time,
  and ElevenLabs' word times. PCM is encoded here (`mp3.rs`, `rusty_mp3`).
- Signing in to OpenRouter (`cloud/sign_in.rs`, `http/sign_in.rs`): OAuth with PKCE, by the
  callback or a pasted code; the key is saved as a typed one is. The callback has no session: the
  unguessable `state` of a started sign-in, used once, lets it in. Its page (`sign_in.html`) and
  the key's label keep upstream's "T3 Code".
- `tests/upstream/record.sh` records what upstream's server answers (with no network and a fake
  provider) into `expected.json`; `tests/it/replay.rs` sends the same requests here.

## What is missing

- No speech engine: nothing transcribes or speaks on this machine. The status says
  `supported: false` with a reason and `voiceTranscription` is off, as upstream has both where its
  engines do not run, so the page offers no model to download. `speech_unavailable` answers
  download, link, prepare and unload. `SpeechFeature::with_engine` is for the tests, which compare
  with upstream where an engine runs.
- Word times for xAI and OpenRouter: upstream finds them with a local speech model. Those
  readings carry the loudness (PCM) and no words, as upstream's do without that model.
- A key that names a secret in a vault is not read (`unreadable-key`).
- `POST /api/voice/synthesis/local/models/link`, the local model store's downloads.
- Words for formulas: `synthesis/math` answers `null` for each (KaTeX and Speech Rule Engine are
  JavaScript). The web app says formulas itself; only clients that cannot would ask.

## What surprised

- Upstream lets only those who may operate read anything of speech, and names the older scope as
  `requiredScope` beside the fine one.
- The encoder is not upstream's LAME: its delay is 1057 samples against 1105, so encoded audio
  differs in bytes and by milliseconds in length. Passed-through MP3 is the same byte for byte.
- `voiceM4a` is `passthrough` here: there is no decoder, so M4A only goes on to providers.

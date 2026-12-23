# talia-speech

Dictation and reading aloud (`apps/server/src/speech`): the `voice` HTTP routes and `/ws/voice`.

## What exists

- The state of dictation, the model catalog (`catalog.json`, upstream's file) and the local reading
  models, answered as upstream answers them.
- Reading aloud with a downloaded model (`reading.rs`, `local.rs`): upstream's own synthesis worker,
  its audio.cpp binding and its sentence and word-time functions run under Node (`host/build.mjs`
  copies them from the pin). Sentences become one stream, words are timed by the aligner when it is
  installed, one text at a time per process, a gone reader cancels, and a process is let go after ten
  idle minutes or when its model is removed. The library is loaded by its path in the pinned folder
  and `koffi` from the packages unpacked beside it; nothing is searched elsewhere. PCM is encoded
  here. The speaking and the aligning models are two processes.
  An engine's folder counts only while every file its mark names is there: with one gone it is
  fetched again, because `require` would look for a missing package in the folders above.
  Several engines may be installed at once: each clears only its own unfinished folders, and one
  that lost a file while it was unpacked does not count.
  Removing a model, to read or to dictate, keeps others waiting until its files are gone.
- The settings routes (acceleration, unload timeout, select, remove) and the cloud keys, which are
  written through `talia_kernel::SettingsWriter` into the secret files.
- Graphics devices: upstream's discovery runs in a process of its own once the dictation engine is
  installed, is kept, and after a failure is tried again a minute later. One can be chosen, and
  `benchmarkTier` says where `auto` comes to.
- M4A for a model here is decoded by the `ffmpeg` on `PATH`, with upstream's arguments and limits
  (`m4a.rs`); `voiceM4a` is `decode` with one and `passthrough` without.
- English dictation is tidied by Hex's cleanup tagger 3 (`cleanup.rs`): upstream's own code over
  `onnxruntime-node` in a process of its own. The model and the runtime are fetched in the
  background at the first such dictation; until then, and when it is late (1 s) or fails, the
  list of filler words does it. It is let go with the speech model.
- Words for formulas (`math.rs`, `synthesis/math`): upstream's own code over KaTeX and Speech Rule
  Engine, whose packages are fetched at the first formula. After a failed or late
  download formulas are read as TeX for ten minutes; the server's end does not wait for words.
- `/ws/voice` (`live.rs`, `socket.rs`): live dictation on the same worker.
- Models on this machine (`store.rs`, `slot.rs`, `local.rs`): download with progress, pause, go
  on, remove and link. A file is used only when its SHA-256 is the catalog's. A linked model is a
  symbolic link; removing it never touches the file. A dictation model is installed only with the
  engine that runs it: without that it is offered for download, which fetches what is missing, and
  linking it again installs the engine too.
- Dictation with a downloaded model, from an upload or while the person speaks (`recognizer.rs`, `engine/`, `host/`):
  upstream's own worker runs under the machine's Node.js as a child process and loads upstream's
  native packages. It gets a few variables of the environment and no others, and its process
  group is killed with it; it ends by itself when the server is killed. The model stays loaded for
  the time the person set. The Node.js is asked what it is with the same environment, and the
  program it names is the one that runs. The binding is told which library to load
  (`TRANSCRIBE_LIBRARY`).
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
  `tests/upstream/record-reading.mjs` runs upstream's local reading over a made-up audio.cpp
  (`tests/it/audio_binding.js` stands for `koffi`) into `reading.json`; `tests/it/reading.rs`
  compares the texts, options, voices, words, levels and refusals.

## What is missing

- Reading aloud was never tried with a real model: neither the real audio.cpp library nor, on
  macOS or arm64, anything at all. The tests stand a made-up library behind upstream's binding.
  Dictation and the graphics device list were not tried with a real engine either.
- The tagger was compared with upstream's once by hand with the real model and runtime on linux
  x64 (the same texts); the tests use a made-up model. macOS x64 has no tagger: `onnxruntime-node`
  has no binary for it, so the word list does it there.
- Formula words were compared once by hand with the real packages; the tests use made-up ones.

## What is downloaded

Only when a person asks for something that needs it: never at start, never for showing a page.
Each is checked against the digest before it is used, and deleted when it does not match.
Requests go out through `talia-net`, so the proxies of the environment apply.
Sizes are bytes.

| Part | Address | Version | Check | Licence | linux x64 | linux arm64 | macOS arm64 | macOS x64 |
|---|---|---|---|---|---|---|---|---|
| Binding | registry.npmjs.org `transcribe-cpp` | 0.6.0 | SHA-512 of upstream's lockfile | MIT | 63,766 | 63,766 | 63,766 | 63,766 |
| Its library | registry.npmjs.org `@transcribe-cpp/…` | 0.6.0 | same | MIT (ggml too) | 22,884,209 | 18,556,425 | 2,907,098 | 1,948,842 |
| koffi | registry.npmjs.org `koffi` | 3.3.6 | same | MIT | 304,300 | 304,300 | 304,300 | 304,300 |
| koffi's binary | registry.npmjs.org `@koromix/koffi-…` | 3.3.6 | same | MIT | 608,658 | 605,117 | 411,208 | 455,879 |
| audio.cpp | github.com/pingdotgg/audio.cpp releases | t3-2026.11.30 | SHA-256 of upstream's `runtime.ts` | Apache-2.0; espeak-ng in it is GPL-3.0 | 49,079,881 | 42,474,999 | 16,899,419 | 18,015,764 |
| Tagger's runtime | registry.npmjs.org `onnxruntime-node`, `-common` | 1.31.1 | SHA-512 of upstream's lockfile | MIT | 115,463,633 | 115,463,633 | 115,463,633 | none |
| Tagger 3 | github.com/anomalyco/hex releases | `model-cleanup-tagger-3` | SHA-256 of upstream's `CleanupTagger.ts` | MIT; weights Apache-2.0 | 26,975,342 | 26,975,342 | 26,975,342 | none |
| Formula packages | registry.npmjs.org `katex`, `speech-rule-engine` and its three | 0.18.10, 4.1.5 | SHA-512 of upstream's lockfile | MIT; the engine Apache-2.0 | 2,520,949 | 2,520,949 | 2,520,949 | 2,520,949 |
| Models, Silero, aligner | huggingface.co | upstream's revision | upstream's SHA-256 | each model's own; the aligner is CC BY-NC 4.0 | per model | | | |

The engine of dictation is 23.9 MB (linux x64), 19.5 MB (linux arm64), 3.7 MB (macOS arm64) or
2.8 MB (macOS x64), and the engine of reading aloud 50.0 MB, 43.4 MB, 17.6 MB or 18.8 MB; each is
fetched with the first model that needs it and counted in its progress. Upstream ships `koffi` with
its server, so its download sizes for reading are smaller by the two `koffi` rows. Node.js 22 or newer
is not downloaded, and neither is `ffmpeg`: the person installs them (Node.js may be named with
`TALIA_NODE`). Upstream ships the tagger's runtime and the formula packages with its server. Of
`onnxruntime-node` only this machine's binary is unpacked. An engine's folder has a
digest of its pins in its name, so a new pin is a new folder, and it counts only once all of it
is on disk.

Left as they are:

- A killed server's speech process ends only after the native call it is in (as upstream).
- A local reading has no limit of its own (as upstream): audio that does not end is kept in memory
  and other readings and removing the model wait; native calls have no time limit.
- The linux builds need glibc 2.28 or newer. Reading checks it as upstream does (the version Node
  reports) and says so; dictation does not check (as upstream).
- A linked file that was checked is known again by its size, times (change time too) and inode, not
  hashed each time.

## What surprised

- Upstream's speech worker talks over Node's channel to its parent. `host/host.mjs` gives it that
  channel over pipes, so the worker runs unchanged (`host/build.mjs` copies it from the pin).
- A model's load and its use are one at a time, so a recording that starts while a model loads
  ahead of it waits for that load.
- Upstream lets only those who may operate read anything of speech, and names the older scope as
  `requiredScope` beside the fine one.
- The encoder is not upstream's LAME: its delay is 1057 samples against 1105, so encoded audio
  differs in bytes and by milliseconds in length (word times of local reading are 48 samples
  earlier than upstream's). Passed-through MP3 is the same byte for byte.

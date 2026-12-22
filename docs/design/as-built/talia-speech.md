# talia-speech

Dictation and reading aloud (`apps/server/src/speech`): the `voice` HTTP routes and `/ws/voice`.

## What exists

- The state of dictation, the model catalog (`catalog.json`, upstream's file) and the local reading
  models, answered as upstream answers them where nothing is installed.
- The settings routes (acceleration, unload timeout, select, remove) and the cloud keys, which are
  written through `talia_settings::SettingsPatcher` into the secret files.
- `/ws/voice`: every start is refused as upstream refuses one that failed.
- Dictation through OpenAI, xAI, OpenRouter or ElevenLabs with the user's key (`cloud/`), with the
  user's spellings and without filler words (`text.rs`), and their catalogs for reading aloud.
- `tests/upstream/record.sh` records what upstream's server answers (with no network and a fake
  provider) into `expected.json`; `tests/it/replay.rs` sends the same requests here.

## What is missing

- No speech engine: nothing transcribes or speaks on this machine. `speech_unavailable` answers
  download, link and prepare.
- Reading aloud through a provider: the stream route answers `unavailable`.
- A key that names a secret in a vault is not read (`unreadable-key`).
- `POST /api/voice/synthesis/math`, the OpenRouter sign-in, the local model store's downloads.

## What surprised

- Upstream lets only those who may operate read anything of speech, and names the older scope as
  `requiredScope` beside the fine one.
- `voiceM4a` is `passthrough` here: there is no decoder, so M4A only goes on to providers.

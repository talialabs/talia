# Voice: the native app against the web app

Upstream `6deba9acf3` (`VoiceSettingsPanel.tsx`, `CloudVoiceConfiguration.tsx`,
`ComposerSpeechButton.tsx`, `useEnvironmentSpeechInput.ts`, `voiceInputSession.ts`,
`useDictationShortcut.ts`), read on Dec 23. Reading aloud and raw audio are left
out. "same" is from reading both, not from running them side by side.

56 lines: 27 same, 11 differ, 18 missing.
(Message field 11/3/13,
Voice page 16/8/5.)

## Message field and other fields

| Web | Here | Where (native/crates) |
|---|---|---|
| Mic button: record, finish, retry, record again, skip cleanup | same | app/src/dictation_view.rs:20 |
| Three bars that follow the voice, spinner, alert | same | dictation_view.rs:95,205 |
| Tooltip names the dictation shortcut | missing | dictation_view.rs:20 |
| Level line: over an empty field, or floating above a draft | missing |  |
| Words as they are heard | same | dictation_view.rs:221 |
| Right click: Finish / Cancel / Dismiss voice input | missing |  |
| Escape cancels, or dismisses an error | same | app/src/app/dictation.rs:1023 |
| Off, not connected or cannot transcribe: a dimmed mic that says why | missing: the button is not drawn | dictation_view.rs:20 |
| Another recording already runs | same | dictation_view.rs:20 |
| No model yet: downloaded beside the mic (same machine) or a setup dialog | differs: the mic opens Settings | dictation_view.rs:177 |
| Percent and Cancel beside the mic while that download runs | missing |  |
| Model warmed when the pointer or focus reaches the mic | missing |  |
| Send or Return while recording: written down, then sent | same | app/dictation.rs:1032,1059 |
| Another thread is opened: recording goes on in the draft | differs: it is finished, the words kept | app/dictation.rs:1071 |
| A pill at the top for the recording that is off screen | missing |  |
| "No speech heard" for 2.5 s | same | app/dictation.rs:70 |
| Failed transcription is sent again from the kept recording | same | app/dictation.rs:655 |
| Cleanup: status, skip, the original added when it fails | same | app/dictation.rs:165,1340 |
| Microphone refused: says to allow it in the system settings | differs: shorter sentence | app/dictation.rs:914 |
| Shortcut: Auto, Hold, Toggle; 300 ms | same | app/dictation.rs:73,692 |
| The shortcut records into the focused comment field | missing: only the message field | app/src/app/shortcuts.rs:217 |
| Mic in a comment on a quote | same | dictation_view.rs:108 |
| Mic in a comment on a diff line | missing | app/src/diff_comments.rs |
| Mic in a pull request's line comment | missing | app/src/pull_review_view.rs |
| Mic in a pull request's review form | missing | app/src/pull_review_view.rs |
| Mic in an issue's comment | missing | app/src/issues_view.rs |
| Mic in a comment on the page preview | missing | app/src/browser_mark_view.rs |

## Settings, Voice

| Web | Here | Where (native/crates) |
|---|---|---|
| Transcribe with: Off, servers, providers | differs: this server only; no other servers, no Apple Speech | dictation_view.rs:278 |
| "X can't transcribe audio locally. Choose another destination." | missing | dictation_view.rs:278 |
| Consent before a provider hears anything | same | dictation_view.rs:385 |
| Manage key: save, enable, remove | differs: rows "API keys" at the foot, not a button by the choice | app/src/voice_keys_view.rs:213 |
| OpenRouter's model, as a row and in the dialog | missing |  |
| "Model" row: the model offered for the language, Download / Use / Ready | missing: only the list | app/src/speech_models_view.rs:224 |
| Language, its list and what is said of it | same | app/src/voice_device_view.rs:15 |
| "Checking which languages the model supports…" | missing | voice_device_view.rs:213 |
| Advanced fold: Microphone, Recognition, Models, Dictionary, Cleanup | differs: one flat page, other order | dictation_view.rs:278 |
| Microphone order: move, drag, forget | same | app/src/voice_mic_view.rs:231 |
| Refresh microphones | same | voice_mic_view.rs:405 |
| Test microphone: ten seconds, played back | same | app/src/app/dictation/mic_test.rs |
| Dictation shortcut mode | same | app/src/voice_words_view.rs:395 |
| Translate, silence filtering, filler words | same | voice_words_view.rs:231 |
| Device settings locked, with the reason, while a project is picked | differs: only the dictionary says it | voice_words_view.rs:173 |
| Streaming, hardware, unload model | same | app/src/voice_engines_view.rs:83 |
| Model memory, Unload now | differs: asked while the page is open (no fold) | voice_engines_view.rs:163 |
| Models: search, languages, order, downloaded only, benchmarks | same | app/src/voice_models_view.rs:151 |
| Badges: Recommended, Faster, More accurate, Streaming, Translate | differs: no icons | voice_models_view.rs:249 |
| Download progress | differs: percent only, no bar | speech_models_view.rs:40 |
| Download, cancel, use, delete, stop using a file | same | speech_models_view.rs:40 |
| Use a file that is already there | same | voice_engines_view.rs:190 |
| Test model, its words, close | same | voice_engines_view.rs:226 |
| Test model: why it cannot, in place of the button | missing | voice_engines_view.rs:226 |
| Your dictionary, aliases | same | voice_words_view.rs:111 |
| Shared and project dictionary | same | voice_words_view.rs:184 |
| Clean up transcripts; separate cleanup model and effort | same | voice_words_view.rs:279 |
| Cleanup instructions: built-in or own | same | voice_words_view.rs:334 |
| Correction cue | differs: other description | voice_words_view.rs:376 |

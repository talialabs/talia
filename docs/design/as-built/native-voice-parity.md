# Voice: the native app against the web app

Upstream `6deba9acf3` (`VoiceSettingsPanel.tsx`, `CloudVoiceConfiguration.tsx`,
`ComposerSpeechButton.tsx`, `useEnvironmentSpeechInput.ts`, `voiceInputSession.ts`,
`useDictationShortcut.ts`), read on Dec 23. Reading aloud and raw audio are left
out. "same" is from reading both, not from running them side by side.

57 lines: 41 same, 6 differ, 10 missing. The settings were brought in line on Dec 25.

## Message field and other fields

| Web | Here | Where (native/crates) |
|---|---|---|
| Mic button: record, finish, retry, record again, skip cleanup | same | app/src/dictation_view.rs:20 |
| Three bars that follow the voice, spinner, alert | same | dictation_view.rs:95,205 |
| Tooltip names the dictation shortcut | same (no test reads the tooltip) | dictation_view.rs:20 |
| Level line floating over the composer while recording and writing down | differs: no rise into place, reduced motion not followed | dictation_view.rs `level` |
| Words as they are heard | same | dictation_view.rs:221 |
| Right click: Finish / Cancel / Dismiss voice input | same | dictation_view.rs `menu` |
| Escape cancels, or dismisses an error, also off screen once nothing else takes the key | same | app/src/app/dictation.rs, dictation_view.rs `escape_away` |
| Off, not connected or cannot transcribe: a dimmed mic that says why | same | dictation_view.rs:20 |
| Another recording already runs | same | dictation_view.rs:20 |
| No model yet: downloaded beside the mic (same machine) or a setup dialog | differs: the mic opens Settings | dictation_view.rs:177 |
| Percent and Cancel beside the mic while that download runs | missing |  |
| Model warmed when the pointer or focus reaches the mic | missing |  |
| Send or Return while recording: written down, then sent | same | app/dictation.rs:1032,1059 |
| Another thread is opened: recording goes on in the draft | same; words said into a queued message's edit stay with that edit, or are said not to be added; for a thread that left the list (archived or deleted) they are kept and also shown in the message | app/dictation.rs `dictation_leaves`, `dictated` |
| A pill at the top for the recording that is off screen | same | dictation_view.rs `away` |
| Screen locked, sleep, user switched | differs: the microphone closes, the words are kept | app/dictation.rs `close_microphones` |
| "No speech heard" for 2.5 s | same | app/dictation.rs:70 |
| Failed transcription is sent again from the kept recording | same | app/dictation.rs:655 |
| Cleanup: status, skip, the original added when it fails | same | app/dictation.rs:165,1340 |
| Microphone refused: says to allow it in the system settings | same | app/dictation.rs:914 |
| Shortcut: Auto, Hold, Toggle; 300 ms | same | app/dictation.rs:73,692 |
| The shortcut records into the focused comment field | missing: only the message field | app/src/app/shortcuts.rs:217 |
| Mic in a comment on a quote | same | dictation_view.rs:108 |
| Mic in a comment on a line of the diff or of a file | same | app/src/diff_comments.rs, `Field::Note` |
| Mic in a pull request's line comment | missing | app/src/pull_review_view.rs |
| Mic in a pull request's review form | missing | app/src/pull_review_view.rs |
| Mic in an issue's comment | missing | app/src/issues_view.rs |
| Mic in a comment on the page preview | missing | app/src/browser_mark_view.rs |

## When the microphone is open

From the press (or the allowed system question) until Finish, Cancel, the
server losing the keyboard, being put aside or being paired again (what was
said is still written down, into its own field), the recording's thread, draft or project being
deleted here, a locked screen, sleep or a user switch, or the app going. It
shows as the message field's button while that field is on screen, else as the
pill at the top of the window (another thread, a page, Settings, the welcome).
Another application in front, or talia hidden or minimised: it stays open, and
only the system's own sign shows it (the web app's tab does the same). Closing
the window ends the app, and the microphone with it. Linux tells the app of no
screen lock.

## Settings, Voice

| Web | Here | Where (native/crates) |
|---|---|---|
| Transcribe with: Off, every server, the providers through each; with nothing chosen the server on this machine | differs: no Apple Speech, one sign for all providers | app/src/voice_page_view.rs `destination` |
| "X can't transcribe audio locally. Choose another destination." | same | voice_page_view.rs `destination` |
| Consent before a provider hears anything | same | voice_page_view.rs `consent` |
| Manage key: save, enable, remove | same; the rows "API keys" below as well; the button spins until the server has said whether the key may be changed | voice_page_view.rs `manage_key`, app/src/voice_keys_view.rs |
| OpenRouter's model, as a row and in the dialog | missing |  |
| "Model" row: the model offered for the language, Download / Use / Ready | same | voice_page_view.rs `summary` |
| Language, its list and what is said of it | same | app/src/voice_device_view.rs |
| "Checking which languages the model supports…" | same | voice_device_view.rs `language` |
| Advanced fold: Microphone, Recognition, Models, Dictionary, Cleanup | same | voice_page_view.rs `groups` |
| Microphone order: move, drag, forget | same | app/src/voice_mic_view.rs |
| Refresh microphones | same | voice_mic_view.rs |
| Test microphone: ten seconds, played back | same | app/src/app/dictation/mic_test.rs |
| Dictation shortcut mode | same | app/src/voice_words_view.rs |
| Translate, silence filtering, filler words | same, also with "Off" | voice_words_view.rs `recognition` |
| Device settings locked, with the reason, while a project is picked | differs: only the dictionary says it | voice_words_view.rs |
| Streaming, hardware, unload model | same | app/src/voice_engines_view.rs |
| Model memory, Unload now | differs: asked while the page is open (no fold) | voice_engines_view.rs |
| Models: search, languages, order, downloaded only, benchmarks | same; typing over the languages marks the first that fits, in the web app none | app/src/voice_models_view.rs `toolbar` |
| Badges: Recommended, Faster, More accurate, Streaming, Translate | same | voice_models_view.rs `badges` |
| Download progress | same | speech_models_view.rs |
| Download, cancel, use, delete, stop using a file | same | speech_models_view.rs |
| Use a file that is already there | same | voice_engines_view.rs |
| Test model, its words, close | same | voice_engines_view.rs |
| Test model: why it cannot, in place of the button | missing | voice_engines_view.rs |
| Your dictionary, aliases | same | voice_words_view.rs |
| Shared and project dictionary | same | voice_words_view.rs |
| Clean up transcripts; separate cleanup model and effort | same | voice_words_view.rs |
| Cleanup instructions: built-in or own | same | voice_words_view.rs |
| Correction cue | same | voice_words_view.rs |

## Where the sound goes

One choice for the device, `voice-destination.json` in the app's folder (`Destination` in
client/src/dictation.rs). What earlier versions chose for single servers (`voice.json`) is read, and
never written, until the first choice for all. With nothing chosen the first server on this machine
that has an engine is ready, and the first press of the microphone keeps it as the choice; a provider
is never a default.

The destination may be another server than the thread's (app/src/app/dictation/destination.rs). The
thread's server keeps the recording, its draft and the cleanup; what it asks of the transcription is
carried by `App::relay_voice` to the destination's screen, which sends it over its own connection
under a number of its own (`Guest`), and what comes back is carried the other way. `App::tend_voice`
tells every screen what the destination offers. A destination that was paired again or removed ends
the recordings it had with a message that says so.

On the page, the engine's rows (Model, Streaming, Hardware, Models) are drawn from the destination's
screen and pressed there (`own_machine`); while they are shown that server is asked for its models as
if the page were its own (`look_at_voice`). A provider's key is saved on the server it is used
through.

Read aloud reads through the thread's own server: no choice of another server and no local voices.
The row "Word timing" downloads the server's model, stops its download and, after a question, deletes it. Not while
something is read.

The rows and their order are also refurnish's; from it come Raw audio as a row above Advanced and the
words of "Streaming transcription". Its switch "Show words while dictating" is missing here.

# talia-web

The HTTP side apart from the socket and sign-in. `WebFeature` registers the
router's fallback, `attachments.createUploadUrl`, `attachments.delete`,
`assets.createUrl`, `assets.persistChatAttachments` and the `Environment`
service (the descriptor). It needs `ServerOptions` and `Env`, and uses
`SettingsReader` when there is one.

`IntakeFeature` provides the kernel's `CommandIntake`, which every client
command goes through (`ThreadMessageIntake.dispatchCommand`). It needs
`Dispatcher`, `EventSink`, `Reads`, `ServerOptions` and `Env`.

## Exists

- The built web app with upstream's headers, weak `ETag`s, immutable assets
  from the build manifest, zstd, brotli, gzip and deflate, and CORS.
- `/.well-known/t3/environment`, with the environment id kept in the state folder
  and `databaseMigration` from the store's newest migration.
- Attachment uploads and asset URLs for attachments, with ranges and validators.
- `claims`: pending uploads become a thread's own, also for `talia-launch`.
- The intake: uploads on messages, queued edits and question answers (with the
  paths written into answers), guest messages' files, `/logout` edits without
  `providers:manage`, and the refusal of a turned-off provider.
- `talia_web::around_routes`, a middleware with CORS and compression for the routes of other features. `talia-server`
  has to apply it, or their `OPTIONS` requests are refused. Of the bodies without a length it compresses only
  JSON; anything else, an event stream say, passes as it is.

## Missing

- Project favicons are not looked for: every project gets upstream's answer for
  one without, and the app draws initials.
- Other asset kinds (workspace files, source control media): a defect.
- Uploads over 50 MiB: refused, as talia cannot tell a direct connection.
- Text extraction from documents, the MCP app and escape scripts in served HTML.
  An answer therefore names no extracted text.
- In the intake: the import of legacy transcripts before a command
  (`ensureCommandTranscripts`), and `prepared-run.retry` goes to the engine, not
  to the launch service's `retryPreparation`.
- Compression of files over 16 MiB.
- The advertised capabilities are `attachmentUploads`, `fileAttachments` and
  `wsAckWindow`; each feature adds its own through `EnvironmentCapabilities`.

## Surprises

- Upstream compresses the descriptor only because its capability list is long.
- A token with a trailing dot (`a.b.`) is accepted, `a.b.x` is not.

## Proof

`tests/upstream/record.sh` records upstream's static route, its server, its
helpers and its intake (`intake-cases.json`); `cargo test` replays them. The
turned-off provider is not recorded: it is the thread service's, which the
intake recorder stands in for.

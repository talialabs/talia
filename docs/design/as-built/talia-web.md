# talia-web

The HTTP side apart from the socket and sign-in. `WebFeature` registers the
router's fallback, `attachments.createUploadUrl`, `attachments.delete`,
`assets.createUrl`, `assets.persistChatAttachments` and the `Environment`
service (the descriptor). It needs `ServerOptions` and `Env`, and uses
`SettingsReader` when there is one; `FileAssets` (`talia-files`) for files of
the machine and `Reads` for images in tool output.

`IntakeFeature` provides the kernel's `CommandIntake`, which every client
command goes through (`ThreadMessageIntake.dispatchCommand`). It needs
`Dispatcher`, `EventSink`, `Reads`, `ServerOptions` and `Env`.

## Exists

- The built web app with upstream's headers, weak `ETag`s, immutable assets
  from the build manifest, zstd, brotli, gzip and deflate, and CORS.
- `/.well-known/t3/environment`, with the environment id kept in the state folder
  and `databaseMigration` from the store's newest migration. Upstream's
  `T3CODE_ENVIRONMENT_LABEL` and `T3CODE_ENVIRONMENT_MACHINE_KIND` name the
  machine and its kind; the `environmentName` setting goes before the first.
- Attachment uploads and asset URLs for attachments, with ranges and validators.
- `POST /api/observability/v1/traces`, the app's browser traces (`traces.rs`):
  only from a session that may operate, plain, gzip or deflate, answered as
  upstream's route answers. The batch reaches `arrived`, which drops it: a trace
  file and a collector are missing. What is sent is bounded to 4 MiB, which
  upstream does not do.
- Asset URLs for `media-file`, `workspace-file` and `draft-workspace-file`
  (what may be served is `talia-files`' `assets.rs`; signing and the answer are
  here), images in tool output, and upstream's headers, sandbox policies,
  ranges, validators, the scroll script of previewed pages and the escape
  script of fullscreen HTML. `github-media` is refused with upstream's error, so
  the app loads the address as written.
- The document of an MCP app (`mcp_app.rs`, `renderIntent: "mcp-app"`): the theme, cookie and document scripts, and the proof for the frame's host. The scripts and served bytes are upstream's (`tests/upstream/mcp-app.mjs`).
- `claims`: pending uploads become a thread's own, also for `talia-launch`.
- The intake: uploads on messages, queued edits and question answers (with the
  paths written into answers), guest messages' files, `/logout` edits without
  `providers:manage`, and the refusal of a turned-off provider.
- The effect `attachment.cleanup` (`cleanup.rs`): removes the named files and
  the extracted text beside them, only directly inside the attachments folder (a
  link goes, not its target). What a deleted thread names is decided when it is
  deleted (`Reads::thread_attachment_ids`, upstream's rule: not what a live fork
  shows); an edited queued message's dropped files stay if the thread still
  names them.
- `talia_web::around_routes`, a middleware with CORS and compression for the routes of other features. `talia-server`
  has to apply it, or their `OPTIONS` requests are refused. Of the bodies without a length it compresses only
  JSON; anything else, an event stream say, passes as it is.

## Missing

- Project favicons are not looked for: every project gets upstream's answer for
  one without, and the app draws initials.
- Private pull request media is not fetched with the host's credential.
- Native app icons and theme backgrounds are signed and then not found (there
  are none on Linux, and talia publishes no themes).
- Uploads over 50 MiB: refused, as talia cannot tell a direct connection.
- Text extraction from documents.
  An answer therefore names no extracted text.
- In the intake: the import of legacy transcripts before a command
  (`ensureCommandTranscripts`). `prepared-run.retry` is dispatched and starts
  the preparation (`RunPreparations`), after waiting for the folder of a stopped
  run to be free. A client's Stop calls off a retry that still waits; a Stop
  that another part of the server sends does not.
- Compression of files over 16 MiB.
- The advertised capabilities are `attachmentUploads`, `fileAttachments` and
  `wsAckWindow`; each feature adds its own through `EnvironmentCapabilities`.

## Surprises

- Upstream compresses the descriptor only because its capability list is long.
- A token with a trailing dot (`a.b.`) is accepted, `a.b.x` is not.

## Proof

`tests/upstream/record.sh` records upstream's static route, its server, its
helpers, its intake (`intake-cases.json`) and its file assets
(`files-cases.json`: 92 requests with what each serves, and what changes between
issuing a URL and fetching it); `cargo test` replays them. The
turned-off provider is not recorded: it is the thread service's, which the
intake recorder stands in for.

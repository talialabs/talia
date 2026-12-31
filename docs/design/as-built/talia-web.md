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
  Over 50 MiB (to 2 GiB) only over a direct route (`talia_app::route_of`):
  room for twice the file and 1 GiB must be free (`room.rs`), a quiet upload is
  given up after five minutes, and an unfinished file goes with its request.
  A stop ends the uploads under way and waits for their files to go; what a
  crash leaves goes with the sweep of pending uploads, an hour later. The config
  tells a direct client the larger limit, with `tailscalePeer` when the peer
  itself is on the tailnet.
- "Done" (`user_action.rs`): a `message.dispatch` with talia's own `doneTaskIds`, once accepted, takes the mark that needs the user off those tasks that have it, for every device. What the user writes about it instead ("About: …") carries no `doneTaskIds` and leaves the mark. A replayed command does nothing. The field reaches the intake only because `keep_added` (`talia-server`, `methods.rs`) names it: upstream's schema drops it, so each field that talia adds to a payload belongs there. Why no mark was taken down is in the log. If the agent's process does not answer in five seconds the mark stays, and the agent, which has the message, takes it down. Upstream's server drops the field, and the app shows the mark again if it is still there after the agent's turn. The turn that the message starts may have read the provider thread before the mark was gone, and a run writes its first copy again at its end. So `resume` and `start_turn` of Claude (`renew_marks`) and `resume` of OpenCode take the marks from what the live session knows.
- The background image of a published theme.
- `POST /api/observability/v1/traces`, the app's browser traces (`traces.rs`):
  only from a session that may operate, plain, gzip or deflate, answered as
  upstream's route answers. The batch reaches `arrived`, which drops it: a trace
  file and a collector are missing. What is sent is bounded to 4 MiB, which
  upstream does not do.
- Asset URLs for `media-file`, `workspace-file` and `draft-workspace-file`
  (what may be served is `talia-files`' `assets.rs`; signing and the answer are
  here), images in tool output, and upstream's headers, sandbox policies,
  ranges, validators, the scroll script of previewed pages and the escape
  script of fullscreen HTML. `github-media` is for pictures of a
  private pull request (below).
- Smaller copies of pictures (`copies.rs`, `shrink.rs`), only for a client that asks `assets.createUrl` for one with
  `fit: {width, height}` beside `resource`; T3 Code's web app never does. The room is signed into the address. The right
  to the file is checked at each request, before a kept copy is looked for. Only from PNG, and lossless again: no other
  format is made smaller without being made worse. The rest is sent whole: other formats, animated and interlaced PNG,
  files under 100 KB or over 64 MB, more than 40 million pixels, and a copy that came out no smaller than its file.
  A picture is read row by row, so what is held is the copy and its file, 50 MB at most with 2,048 pixels a side, the most
  that may be asked for. The limits are looked at before anything is unpacked, and it is read from the file that was opened
  to be sent, not from its path. Two are made at a time; who waits longer than 0.4 s, for a place or for the making, gets
  the file, and what was begun is finished for the next one. After one that took longer nobody waits until one was made
  in time again, so a slow machine costs the first pictures 0.4 s once. Copies are kept in `caches/small-pictures`
  of the state folder, 64 MB of them, a week after they were last sent, and only as long as the file is the same: a copy
  begins with the revision and the path of what it was made from. The sweep of uploads clears the rest, on a
  thread nobody waits for: an original can be on a disk that does not answer. The 64 MB hold also then, because they are
  counted before any original is looked at.
- The document of an MCP app (`mcp_app.rs`, `renderIntent: "mcp-app"`): the theme, cookie and document scripts, and the proof for the frame's host. The scripts and served bytes are upstream's (`tests/upstream/mcp-app.mjs`).
- `claims`: pending uploads become a thread's own, also for `talia-launch`.
- The intake: uploads on messages, queued edits and question answers (with the
  paths written into answers), `/logout` edits without
  `providers:manage`, and the refusal of a turned-off provider.
- `prepared-run.retry` starts the preparation again (`RunPreparations`), after
  the folder of a stopped run is free. A Stop calls off a retry that still
  waits, whoever sends it (a client, an agent's tool, a delegation's cancel):
  the intake is the engine's `StopListener`, and the retry looks under the
  thread's lock. The engine refuses it then (`DispatchOptions::called_off`), so
  it is recorded as refused. A stop that is a `run.interrupt` (a workflow's cancel) does not,
  as upstream's does not.
- The effect `attachment.cleanup` (`cleanup.rs`): removes the named files and
  the extracted text beside them, only directly inside the attachments folder (a
  link goes, not its target). What a deleted thread names is decided when it is
  deleted (`Reads::thread_attachment_ids`, upstream's rule: not what a live fork
  shows); an edited queued message's dropped files stay if the thread still
  names them.
- `talia_web::around_routes`, a middleware with CORS and compression for the routes of other features. `talia-server`
  has to apply it, or their `OPTIONS` requests are refused. Of the bodies without a length it compresses only
  JSON; anything else, an event stream say, passes as it is.
- Compression (`packed.rs`). Upstream compresses each answer as it is sent. talia reads the whole body first, so it
  limits what that costs: two bodies at a time, 16 MiB each at most. Each file of the web app is compressed once per
  algorithm, on the first request; whoever asks meanwhile waits for the same bytes, which are kept (another inode, size,
  time of change or ctime is another file; HTML too, whose size and time a deployment can keep, as upstream notes). At most 64 of them wait for their turn. Beyond that, and for any other
  file when both turns are taken, the answer goes out uncompressed, which a client that offered compression has to
  accept anyway. What is held whole for one answer (a page that gets a script, a file whose tag is made of its bytes, a
  picture of a tool, compressed bytes that are not kept) counts against 128 MiB until it is sent; two files at a time are
  read for that. When they are used up it gets a 503, or goes out uncompressed if only that would take more. Such an
  answer may not pause either; only one that is read from its file as it is sent may. What the routes of other features answer is not limited: it is in memory already, and a stranger gets
  only small answers from them. The files are not compressed at the start: that would cost every start several seconds of processor
  and the memory for all of them, and most are never asked for.

## Pictures of private pull requests

A signed address of the kind `github-media` is answered by `host_media.rs`
(`sourceControlMediaResponse`): talia asks `talia_kernel::HostMedia` for the
file and passes its bytes on as they come, so the login never reaches the
client. An address the host does not claim is refused as before.

With `--dev-url` (`dev.rs`): loopback browsers are sent to the development
server, the paths it proxies here are 404 when nothing answers them, and CORS
lets its pages send their cookie.

## Native app icons

`app_icons.rs` (`NativeAppIconResolver.ts`), for a signed address of the kind
`native-app-icon`. A Mac only; elsewhere the address is 404, as upstream.
`mdfind` and `mdls` find the app, `plutil` reads its `Info.plist`, `sips` makes
a 128 px PNG in `<base_dir>/caches/native-app-icons`; an answer is kept an hour.
Never run on a Mac: the tests stand a script in for the four programs and hold
talia to what upstream's resolver asked such a stand-in, so what the real
programs print (`plutil` for a missing key above all) is only upstream's word.

## Added to upstream's answers

- `x-talia-file-revision` on each answer with a video or sound of the machine (`serve.rs`, `revision`): upstream leaves
  the `ETag` out there, so nothing says whether two parts are of one state of the file. The native app keeps
  parts only where this does. Pages of another origin cannot read it, and the
  web app does not use it.

## Missing

- Pictures and films of a private GitLab merge request are not fetched with
  GitLab's login (GitHub's are, see talia-pull-requests).
- Text extraction from documents.
  An answer therefore names no extracted text.
- In the intake: the import of legacy transcripts before a command
  (`ensureCommandTranscripts`).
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

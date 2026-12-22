# talia-web

The HTTP side apart from the socket and sign-in. `WebFeature` registers the
router's fallback, `attachments.createUploadUrl`, `attachments.delete`,
`assets.createUrl`, `assets.persistChatAttachments` and the `Environment`
service (the descriptor). It needs `ServerOptions` and `Env`, and uses
`SettingsReader` when there is one.

## Exists

- The built web app with upstream's headers, weak `ETag`s, immutable assets
  from the build manifest, zstd, brotli, gzip and deflate, and CORS.
- `/.well-known/t3/environment`, with the environment id kept in the state folder
  and `databaseMigration` from the store's newest migration.
- Attachment uploads and asset URLs for attachments, with ranges and validators.
- `talia_web::around_routes`, a middleware with CORS and compression for the routes of other features. `talia-server`
  has to apply it, or their `OPTIONS` requests are refused. Of the bodies without a length it compresses only
  JSON; anything else, an event stream say, passes as it is.

## Missing

- Project favicons are not looked for: every project gets upstream's answer for
  one without, and the app draws initials.
- Other asset kinds (workspace files, source control media): a defect.
- Uploads over 50 MiB: refused, as talia cannot tell a direct connection.
- Text extraction from documents, the MCP app and escape scripts in served HTML.
- Compression of files over 16 MiB.
- The advertised capabilities are `attachmentUploads`, `fileAttachments` and
  `wsAckWindow`; each feature adds its own through `EnvironmentCapabilities`.

## Surprises

- Upstream compresses the descriptor only because its capability list is long.
- A token with a trailing dot (`a.b.`) is accepted, `a.b.x` is not.

## Proof

`tests/upstream/record.sh` records upstream's static route, its server and its
helpers; `cargo test` replays them.

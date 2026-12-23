# talia-guest

Guest links: one thread, shown for 24 hours to one browser that has no session.
Upstream: `apps/server/src/guest`. The link's host is the public tunnel of
`talia tunnel` (upstream: the one T3 Connect gives). Off until "Guest links" in
Settings > Labs is on.

## What exists

- `guestShare.create` (`service.rs`): `disabled`, `connect_unavailable` while no
  tunnel is open, `thread_unavailable`, `changed`; else the link
  `https://<host>/guest#<share>.<signature>` and the share. The share, the
  guest's name and messages are commands and events of the thread
  (`talia-cmd-thread`, `talia-cmd-message`, rules in `talia-rules/src/guest.rs`),
  compared with upstream's decisions in those crates' `tests/`.
- Ten routes below `/api/guest` (`http/`): redeem, session, events, messages,
  item, history, command-output, render, attachments, media. The page itself is
  the web app's.

## Who is let in

- The invite and the cookie are signatures over the share's id with a key of
  their own (`guest-share-signing-key`, `credentials.rs`). Neither is stored or
  logged. The invite is behind `#`, so the browser does not send it with an
  address, and is taken once: a second browser gets `used`.
- The cookie is `HttpOnly`, `Secure`, `SameSite=Strict`, for `/api/guest` only
  and named after the share. It opens no other route.
- `Shares::authorize` runs for **every** request, not only the first: the share
  is still the thread's, has not run out, was joined, the thread is neither
  archived nor deleted, the setting is on, and the tunnel that serves is the one
  the link was made for. An open stream ends with the event that closes the
  share, at its last hour, when the setting is switched off, and within half a
  minute when the tunnel is gone.
- A guest never sends to an agent. A message waits for the owner, at most three
  at a time; the owner sends, queues or dismisses it.
- What a guest reads is upstream's `SharedThread` view, made by
  `talia-thread-stream/src/shared.rs`: what the owner's client gets, without the
  text of file changes.
- A picture on this machine is served only when a reply this guest was sent
  shows it (`images.rs`), has an image's name and an image's first bytes.

## What a guest may cost

- `limits.rs`: a share sends one message at a time and has at most 8 streams
  open, of the thread and of commands together. A ninth gets a 429, which the
  page shows as a link that ended.
- The room for a message (three that wait, 20 MB of files) is looked at when its
  head is here, by its `Content-Length`, and again before a file is stored. Only
  one of at most 64 KB is read first, so that it gets upstream's answer. The
  decision asks the same rule (`guest_message_fits`), but by then a refusal is a
  row in the database. For the same reason `redeem` says `used` by itself.
- Text is taken out of files after the message was accepted. Storing goes on when
  the guest hangs up, so no file stays that no message names.
- A good cookie vouches for the request (`BodyDeadline`, `talia-server.md`), a
  message before its body; an invite only once it was good.

## Differs from upstream

- Upstream has none of the limits of the section above but those of the decision.
  A message over 64 KB without room gets `busy` or `files_busy` also when
  something else is wrong with it, and any gets `busy` while another is on its way.
  Upstream keeps a receipt of what it refuses here (`parity/known.tsv`).
- Files of a message are held in memory (four files, 10 MB together) and the cookie is
  checked before the body is read; upstream writes them to temporary files.
- `<picture>` with a source for each theme is not read, so such an image on this
  machine stays closed to a guest.
- No analytics events.

## Proof

`src/http/tests.rs` measures what a refused request read, stored and asked.
`talia-server/tests/it/first_turn/guests.rs` goes from the owner's click through
the tunnel to a closed link, with wrong, reused and foreign credentials between.
`parity/scenarios/61-guest-link.mjs` compares calls, routes, cookies and streams
with a running upstream, whose T3 Connect endpoint is seeded and whose
cloudflared is a stand-in. Not compared there: a further page of the history and
the render of an HTML page. The walk step "a guest link" does it in browsers.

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
- Ten routes below `/api/guest` (`http.rs`): redeem, session, events, messages,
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
  share, at its last hour, and within half a minute when the tunnel or the
  setting is gone.
- A guest never sends to an agent. A message waits for the owner, at most three
  at a time; the owner sends, queues or dismisses it.
- What a guest reads is upstream's `SharedThread` view, made by
  `talia-thread-stream/src/shared.rs`: what the owner's client gets, without the
  text of file changes.
- A picture on this machine is served only when a reply this guest was sent
  shows it (`images.rs`), has an image's name and an image's first bytes.

## Differs from upstream

- Files of a message are held in memory (four files, 10 MB together) and the cookie is
  checked before the body is read; upstream writes them to temporary files.
- `<picture>` with a source for each theme is not read, so such an image on this
  machine stays closed to a guest.
- No analytics events.

## Proof

`talia-server/tests/it/first_turn/guests.rs` goes from the owner's click through
the tunnel to a closed link, with wrong, reused and foreign credentials between.
`parity/scenarios/61-guest-link.mjs` compares calls, routes, cookies and streams
with a running upstream, whose T3 Connect endpoint is seeded and whose
cloudflared is a stand-in. Not compared there: a further page of the history and
the render of an HTML page. The walk step "a guest link" does it in browsers.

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
- Of everything guests ask (`Shares::in_turn`) two answers are made at a time, of
  one share and of all together: half of the database's readers. Up to 64 of a
  share wait or hold a connection, and one more gets a 429. An answer that is
  being made keeps its turn until it has ended, also when the guest hangs up: the
  reads go on without them. What a command printed is read in turn too. The one
  read an open stream has on its way when its guest leaves is not counted; every
  such stream had to wait for its turn to be opened.
- A guest's connection is neither a stranger's nor a user's
  (`BodyDeadline::vouch_for_guest`, `talia-server/src/serving.rs`): it is counted
  with its share until its next request or its end, and closed when its client
  takes nothing for a minute.
- Five seconds after a share ends in any way, `Shares::watch` cuts what is still
  open for it, idle connections and a message on its way too. Whoever reads has
  been told `ended` by then; whoever does not would hold the connection.
- The room for a message (three that wait, 20 MB of files) is looked at when its
  head is here, by its `Content-Length`, and again before a file is stored. Only
  one of at most 64 KB is read first, so that it gets upstream's answer. The
  decision asks the same rule (`guest_message_fits`), but by then a refusal is a
  row in the database. For the same reason `redeem` says `used` by itself.
- Text is taken out of files after the message was accepted. Storing goes on when
  the guest hangs up, so no file stays that no message names. A text that is done
  after the message was dismissed is removed again. Known: when the server stops
  between storing and the command, the files (10 MB at most, one message for each
  share) stay in `attachments`, named by nothing and swept by nobody.
- A good cookie vouches for the request, a message before its body; an invite only
  once it was good.

## Differs from upstream

- Upstream has none of the limits of the section above but those of the decision.
  A message over 64 KB without room gets `busy` or `files_busy` also when
  something else is wrong with it, and any gets `busy` while another is on its way.
  Upstream keeps a receipt of what it refuses here (`parity/known.tsv`).
- Files of a message are held in memory (four files, 10 MB together) and the cookie is
  checked before the body is read; upstream writes them to temporary files.
- `<picture>` with a source for each theme is not read, so such an image on this
  machine stays closed to a guest.
- The name of a guest's file has at most 80 characters: a longer one loses its middle and
  keeps its ending. Upstream cuts at 255, without the ending. The owner reads the name before
  they send the message on, in the browser too, where the page is upstream's.
- No analytics events.

## Proof

`src/http/tests.rs` measures what a refused request read, stored and asked.
`talia-server/tests/it/first_turn/guests.rs` goes from the owner's click through
the tunnel to a closed link, with wrong, reused and foreign credentials between.
`parity/scenarios/61-guest-link.mjs` compares calls, routes, cookies and streams
with a running upstream, whose T3 Connect endpoint is seeded and whose
cloudflared is a stand-in. Not compared there: a further page of the history and
the render of an HTML page. The walk step "a guest link" does it in browsers.

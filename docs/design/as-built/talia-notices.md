# talia-notices

Calls the browser of a phone when a thread needs its person or is done (Web Push). The contract with the page and the
account service, and which rule is held by what, stand in `talia-connect.md`, "Notices on the phone". Here is how the
machine's part works.

- `watch.rs` follows the events and reads the threads that changed; `awareness.rs` says how a thread stands (T3's
  `projectThreadAwarenessV2` and `subagentUserWait`); `decide.rs` says when that is news (`publishThreadUnsafe` of
  `AgentAwarenessRelay.ts` and `shouldAlertForActivity`).
- `desk.rs` knows the devices and sends; `book.rs` is the file; `seal.rs` encrypts; `services.rs` is the list of push
  services; `signer.rs` keeps the service's key and signatures; `routes.rs` is for the page.

## The file

`secrets/phone-notices.bin`, 0600, written whole: the addresses, and the last 16 things told of each thread. It goes with
the last address. What was told is written **before** it is sent: after a crash in between, a notice is missing rather
than there twice. A change counts at once, also when the disk does not take it; the next minute tries again. A damaged
file is as good as none, and the log says so without quoting it: the next visit of the page brings the address again.

Of a thread that waits for nobody, what was told is forgotten after a day.

## Who is asked before each notice

Each minute, and before each notice: is this the account the addresses were left under, are the devices still known
(`SessionOwners` of `talia-auth`), were they here in the last 14 days. When that cannot be found out, nobody is called
and nobody forgotten, and it is tried again after 30 seconds. Each try to send looks everything up anew.

`SessionOwners` and `PushSignatures` (`talia-connect`) are the two doors into other crates. The first says whose a session is: the thumbprint
of its key, or the session itself. The second gives the service's key and a signature, and an opaque name of the link
with the account: a link that was ended and made again is another one.

## Sending

Four tries (after 2, 10 and 60 seconds, or as long as the push service says, up to two minutes) for what may pass: no
connection, 408, 429, 5xx. 404 and 410 forget the address. 401 and 403 ask for a new signature, once. Everything else,
a redirect too, ends it. A try ends without a word when a newer notice of the thread is there.

## Other than T3

- T3 tells its service each change, and that one calls. Here it is one step, so there are no heartbeats.
- A project or thread with a new name while it waits does not call again. Each run is told once, also when it is taken out of
  the archive.
- The first look after a start compares with what was told, instead of telling everything that waits once more. When notices are
  turned on for the first time, what waits already is not told.
- A notice that is not delivered is kept for four hours by the push service (T3: five minutes): a phone that was off still
  hears that somebody waits for it.

## How it is proven

`tests/upstream/record.sh` runs T3's own code: 1770 threads and how they stand, and 29 courses of events with the calls that come of them. The
encryption is held against the example of RFC 8291, and each notice in the tests is opened as a browser does it. The push
service of the tests is on 127.0.0.1 and comes in through the constructor; the program has no setting for it.

Not proven: that the real push services take it. No test asks one.

# talia-preview

The preview: the browser tab beside a conversation that the person and the agent share.

## What upstream has (pin e6cb4d2)

Two kinds of browser, chosen per tab by `runtime`:

- **`desktop`**: a webview of the Electron app on another computer than the server's. The server
  only knows that it is there; no agent can use it.
- **`server`**: a tab the server drives (`ServerBrowser`, Playwright over the DevTools protocol), a
  person's and an agent's alike. Its page is one of two:
  - a webview of the Electron app that started the server, which is on the same computer. The server
    drives it through file descriptors the app gave it (`DesktopBrowserChannel`).
  - a headless Chromium on the server, where the app does not take the tab or there is none (the
    session is then `headless`). It is streamed as JPEG frames over the WebSocket
    `/api/preview-stream/ws`; the viewer sends back mouse, key and navigation messages. It runs on
    Linux, macOS and Windows. The browser is a pinned `chrome-headless-shell`, downloaded on first
    use.

Agents' calls always end at the server's browser code. `PreviewAutomationBroker` can still choose
among several hosts, but no client can become one: nothing on the wire leads there.

A person using the web app (no desktop app) sees the **server** browser: the environment
announces `capabilities.serverBrowser`, the app then opens tabs with `runtime: "server"`, and on
the web there is no other preview. So that is what was built here first. With desktop tabs
upstream's server does nothing (they are a session and no page).

The pieces of upstream and where they are here:

| Upstream | Here |
| --- | --- |
| `preview/Manager.ts`: sessions, events, revisions | `sessions.rs` |
| `shared/preview.ts` `normalizePreviewUrl` | `address.rs` |
| `preview/PreviewBrowser.ts` install, `ServerBrowserContexts.ts` launch | `chrome/` |
| Playwright | `cdp.rs`: our own client over `--remote-debugging-pipe` |
| `preview/ServerBrowser.ts`, `ServerBrowserPage.ts`, `SessionControl.ts` | `browser/` |
| `preview/ServerBrowserStream.ts` | `stream.rs` |
| `preview/DesktopBrowserChannel.ts` | `desktop.rs`; who may be the app: `app_socket.rs` |
| `publicProxy.ts`, and how `htmlRender/headlessChrome.ts` starts a browser | `render/`; the drawing is in talia-pages |
| `mcp/toolkits/preview*`, `PreviewAutomationBroker.ts` | `tools/` |

The names of the tools are in talia-mcp's catalogue: `preview_open`, `preview_status`,
`preview_navigate`, `preview_snapshot`, `preview_act`, `preview_wait_for`, `preview_evaluate`,
`preview_resize`, `preview_set_appearance`, `preview_dialog`, `preview_recording_start`,
`preview_recording_stop`, `t3_preview_list`, `t3_preview_close`. `preview.stopLocalServer` and
`subscribeDiscoveredLocalServers` are talia-telemetry's already, and `subscribeHtmlPreviewTheme`
is talia-mcp's.

`preview.clearProfile` closes the profile's browser and its tabs and deletes its directory.

## Who can reach the browser

The browser has **no debugging port**. It is started with `--remote-debugging-pipe`: the protocol
runs over two pipes that only this process holds (fds 3 and 4 of the child). No web page, other
user or agent can connect to it.

`POST /api/preview/open` (`open_route.rs`) lets a session with `preview:operate` open an http(s)
address in a new, shown tab of a thread's browser, as upstream's does. It always answers `{"target":"app"}`. Its caller in upstream, `browser open` with
`BROWSER` set in a thread's terminal, is not built yet (T94).

## Tabs the app on this computer draws

The app can take over a `server` tab: the page is then in the app's own engine, and the server
drives it there, for agents as well (`desktop.rs`). talia's does so with "Open pages on this
computer" on; its half is in `native.md`, "An agent in a tab on this computer".

Upstream's app starts its server and hands it two file descriptors. talia's server runs on its own
and the app comes and goes, so the app has to show two things (`app_socket.rs`):

1. **It is a process of the server's user on the server's computer.** It comes through the socket
   `<state>/preview-app.sock` (mode 0600, in a directory of mode 0700), and the system is asked
   whose process it is. The address it comes from would prove nothing: a proxy and a tunnel come
   from 127.0.0.1 too. The app has to look for the socket in the state directory it knows itself,
   never at a path that a server names.
2. **Its sign-in has `preview:operate`.** The request through the socket is an ordinary one,
   `GET /api/preview/app` as a WebSocket, with the sign-in the app has with this server. So what
   the socket proves is proved for that sign-in: another server the app talks to cannot pass it on.

On the server's port the same route refuses with 403. That is the one line that would change for a
server on another computer; the way itself would stay. Agents run as the same user, so the socket
alone does not keep them out: the sign-in is asked for as everywhere, and one that takes the user's
own is as strong here as at any other route.

What goes over it are upstream's messages, one JSON text each: `attached`, `detached`, `shown`,
`loadFailed` and `cdp` from the app; `cdp`, `release`, `pointer`, `viewerSize` and `turn` to it.

Which tabs the app gets is upstream's choice, but for a tab that the native app opens with `headless: true`, a field
of talia's own in `preview.open`: that one is `headless` from the start and never told to an app. Without the field
nothing is different. Else a `server` tab that is not `headless` is told to the
app every second until it says `attached`, at most 10 s. Then it is `headless` for good and gets the
server's Chromium, and `preview_status` has upstream's `profileWarning`. A tab the app loses keeps
its session, and is taken up again when the app has it back or an agent needs it.
`tests/upstream/desktop_channel.record.ts` and `desktop_choice.record.ts` have upstream's answers.

Differs from upstream, because the app is not there from start to end:

- With no app connected the server takes a tab at once, unless one left less than three seconds ago:
  an app that signs in anew, as at its first start, is gone for a moment, and a tab opened just then
  would be the server's for good. With such an app a tab waits 13 s at most. The warning is still
  given if one was connected since the server started: the agent then lacks the sign-ins of the
  app's tabs all the same.
- An app that leaves loses all its tabs at once. One app at a time; a second one gets 409.
- A tab closed while the app is waited for starts no browser.
- A viewer's size is taken back when the last viewer leaves, not already when it lets go. While
  others stay, the size of the one that left stays too; upstream goes back to the newest of theirs.

- A page of the server's own, which no person is to see and no agent opened, is not told to the app.

Not there yet: `turn` is not sent, a file picker is
held as in the server's browser, a page is not given time to unload when its tab closes, a resize
does not wait until the app has drawn it, and a window that a page opens becomes no tab by itself.

A message has no longest length, as upstream: one over a limit would end the connection for every
tab, and a page decides how long what it logs is. The app has to keep a page's messages short.

## What an agent reads and does

`preview_snapshot`, `preview_act` and `preview_wait_for` read and address the page with
Playwright's own page-side engine (`data/playwright/`, copied from the pinned playwright-core by
`tests/upstream/assets.sh`), in a world of its own in each frame, so the refs, the accessibility
tree and the selector language are upstream's. Passwords and hidden values are masked in what is
read (`browser/masking.rs`, `browser/snapshot.rs`). Keys are pressed from Playwright's US layout.

As Playwright does, a click waits for the page it asks for, looks again once the pointer is over
its target, and a target is looked for again after a navigation. A click that opens a dialog
returns at once and ends when the dialog is answered; anything else waits out its time, as
upstream. What covers a target is never told: it can be a password field with its value.

Less than upstream:

- An `aria-ref` must be the whole locator; upstream's refs cannot be chained either.

## Frames in a process of their own

The pinned headless shell runs a frame of another site in the page's process (upstream starts it
with no site isolation flag, nor do we), where the tab's session reaches it. A frame is kept apart
when its answer asks for that (`Origin-Agent-Cluster: ?1`, as sign-in pages send it), which is
also how the tests get one. `browser/frames.rs` has the browser attach a session to each, nested
ones too, holds it until it is set up, and forgets it when the frame leaves that process.
Its file picker, the person's and the agent's, and copy and cut in it work as in the page, and so
do the agent's `upload` with a locator and a drag inside it, the mouse's and HTML's own. Its
console and network entries are recorded with the page's, as upstream's Playwright records them.

- A snapshot reads each frame's tree and its hidden values in one world, so both are of the same
  document. A frame whose content would be in the tree without its hidden values having been read
  fails the snapshot ("didn't answer"), one that answers nothing stays empty, and a frame that came
  after the capture began is not shown.
  The call that reads a tree, and the one that reads the page's visible text, also return the
  hidden values, which are masked with the rest: a password filled in and cleared between the two
  other readings is not shown (upstream shows it). A value of one frame that another frame shows
  and that is gone before either is read for it is still a gap.
- Element boxes are each frame's own, not the page's, as upstream's Playwright gives them.
- To point into a frame, the places of the frames above it are added up (`way_to`), each of them is
  asked whether something lies over the next one, and typing focuses them from the top. A turned or
  scaled frame is not asked; in one that is apart nothing is clicked, as the browser tells places
  within it as if it were not.
- A click, a hover and a drag's press are guarded in the target's document by Playwright's hit
  target interceptor, in frames and in the page: when the first event would arrive on something
  else, none of them gets through and the action is tried again. A press that lands in another
  document, as when a frame moves from under the pointer altogether, is not seen by it, and is
  reported as done, as upstream. All events of a click are sent before the first answer is waited
  for, as Playwright's click, so an action given up leaves no release to follow once the guard is
  gone; a dialog that opens on the press can then have Chromium drop the release. A guard set up
  after that stops itself when the action would have ended. What the interceptor says about an
  element in the way stays in the page.

## Recordings

`preview_recording_start` and `_stop` record as upstream does: the tab's screencast is painted into
a page of its own, in a context of its own, whose `MediaRecorder` encodes it, with upstream's
script (`data/recording_encoder.js`), so the agent's cursor and clicks are in the video. The video
becomes the thread's attachment. Unlike upstream it always comes out of the encoder's page in
pieces over the protocol, also when large, and a crashed encoder is noticed only at the stop.

## Drawing an agent's page

Not here: `html_preview` and `html_render` are drawn without a browser (talia-pages). `render/` keeps what
runs an MCP app for the native app: a browser started with the arguments of upstream's
`htmlRender/headlessChrome.ts` and an empty profile in a temporary folder of its own, which gets the page from
memory under `http://t3-page.localhost` and keeps the main frame there. Everything the browser asks of the
network goes to a SOCKS5 proxy on loopback (`publicProxy.ts`) that refuses loopback, private, link-local and
multicast addresses and every address this machine holds, resolving names itself. `tests/upstream/proxy.record.ts`
has upstream's answers for the addresses. The browser's process group is killed at the end.

## Files pages download

Chromium saves them under `<state>/server-browser/downloads/` by its own ids
(`browser/downloads.rs`); a finished one moves to a directory of its tab, mode 0600, under an id of
ours with the file's extension. `preview_status` lists them for the agent, the viewer who holds the
tab is offered each as it is saved, and `GET /api/preview-stream/download` (`stream/files.rs`)
serves one to a session with `orchestration:read`, always as an attachment.

- Whose a download is is decided when it begins: the tab of its frame (`cdp.rs` remembers which
  session saw each frame, so no page is asked), else of whoever opened its window. One of no tab is
  stopped.
- A download is stopped when it passes 1 GiB, is one more than a tab's 20 under way, when the
  state's disk has under 1 GiB free, or when its tab closes. Upstream only checks the size of a
  finished file.
- A tab keeps 20 and they are deleted when it closes. What a browser that died was writing is
  deleted then, and what an earlier server left when the server starts.
- As upstream, a blank tab sent to a file stays loading until the file is saved, at most 5 s; an
  agent's `preview_open` of a file says so and keeps the tab.

A window becomes a tab when it has an address or begins a download (`browser/windows.rs`), which is
when upstream's `popup` event fires; one of a download is an empty tab, and the file is its
opener's. A page may have 8 that are neither, and they close with its tab.

## Files a page asks for

The browser's own picker is never shown (`browser/chooser.rs`). The viewer who holds the tab is
offered each one and answers it at `POST /api/preview-stream/upload` (`stream/files.rs`,
`preview:operate`, 20 files, 100 MB in all); an agent's `upload` without a locator answers it with
files of the server. The person's files go into the page as bytes, and 50 MB or more is refused
(409): Playwright takes no more. Unlike upstream, which writes the parts to temporary files and reads
them back, talia keeps them in memory, so they never reach the server's disk. The offer is looked at
before the body is read, and two answers to one offer are read at a time.

A frame kept apart has its own session, which is told to intercept pickers and record copies before
the frame loads (`frame_came`). The offer is answered through that session and closes with the
frame. Copy and cut are read from the page's own session first, then from each such frame's, which
has 5 s to answer.

## HTTP sign-in

A document that asks for a user name and password shows as a dialog of type `auth`
(`browser/sign_in.rs`). The viewer who holds the tab answers it with the credentials, which go to
Chromium; talia does not keep, log or say them in a status, and an agent may only turn the prompt
down. Chromium does keep them, as upstream's does: every tab of the profile, another thread's and an
agent's too, is signed in to that site until the profile's browser closes. A navigation waited for
ends with the prompt, and the next navigation gives the prompt up. Only documents are held for this,
as upstream: what a page loads besides is refused without a word. A held document must not wait for
a busy page, so those events are answered as they arrive (`Tab::at_once`).

## PDF pages

The headless shell cannot show a PDF. A document of the server's own assets that is one is committed
as a stand-in at its address, and the client shows the file (`browser/pdf.rs`, answers compared with
upstream's own). Another PDF is downloaded; so is a pop-up opened straight onto an asset.

## The preview tunnel

`GET /api/preview/tunnel?port=` (`tunnel.rs`) carries a remote desktop's preview to a loopback port
of this machine, one connection per WebSocket, for a session with `terminal:operate`; never to
talia's own port. It ends with the session, with `enablePreviewTunnel` and with the server, and the
capability `previewTunnelSetting` says that the switch is honoured. After its close the server reads
on until the client's, since a socket dropped with bytes unread loses what was still on the way. No
count of tunnels is kept, as upstream; each takes two files (talia-server raises its limit).

Differs from upstream: an organisation's policy (`limits.previewTunnel: false`) does not close it,
as talia reads no managed policy anywhere. A stop reaches the tunnels when the preview's stop hook
runs, after that of the agents' sessions, so they carry on while those end; new ones are refused
from the start of the stop.

## The browser's download

The browser is checked against upstream's size and SHA-256 before anything is unpacked. Beyond
upstream's 15 minutes for it all, the server has 30 s to be reached and the download may stand
still for 60 s. After an install, other versions go, but for the newest of them.

## A machine that is not set up

A browser that cannot start for a blocked sandbox or missing libraries names the command to run:
`sudo … talia browser setup`, with `--base-dir` when the server's home is not `~/.talia` of its
user (upstream always passes it). The panel is told as upstream tells it (a `hostSetup` message,
then close code 4503), the agent and `html_render` get upstream's error text, and the server warns
at its start when Ubuntu's restriction is on and no profile is there. The command is built by
`talia_app::browser_setup_command`, which `talia browser setup` uses too.

`tests/upstream/host_setup.record.ts` records upstream's messages, close reasons and error texts.
A reason over 123 bytes is `sudo env "PATH=$PATH" talia browser setup`, where upstream has its
`npx` command. The end-to-end tests use a script as the browser; no real blocked sandbox or missing
library was tried.

While a page moves (four pictures in 300 ms) a viewer's screencast is half the size and at most
quality 50, and 200 ms after the last picture it is full size again with a sharp still
(`motion.rs`, its counting held against the timings of upstream's two tests). A still is taken
whole and shrunk in the page to what the viewer takes: with a clip scale Chromium laid the page
out at the picture's size, for good when two were taken at once. The sharp still of a page at
rest is taken beside the live pictures, and taken again after the next rest when a newer one beat
it. A still, a snapshot and a recording's two single pictures of a tab are taken one at a time, as
upstream's capture lock has them; upstream also pauses the screencasts for a snapshot and holds the
lock over the whole start and stop of a recording, talia does neither. With a dialog open the
headless shell answers no capture, so a viewer that joins then gets no still. A service worker is
given a `setAppBadge` that does nothing before it starts, as the headless shell would end it for
asking (upstream's `stubWorkerBadges`).
To be that early the browser holds what is new until it is resumed, and it holds a window a script
opens even when the filter attaches no pages: pages are attached too, only to be let go at once.

## Missing

Not built:

- Drawing an agent's page, as upstream: WebRTC is taken away only in frames of the page's own
  process. A frame of another site still has `RTCPeerConnection`; its UDP is shut off, but the
  names of ICE servers can be looked up outside the proxy.
- Drawing, as upstream: the proxy does not refuse a public address that NAT leads back to this
  machine, `168.63.129.16` or `fec0::/10`.

Less than upstream:

- A drag whose press was held back is given up with the guard stopped before the button is let go.
  Whether the page can then see a click of it is suspected only.
- The network entries forget all requests in flight once 2,000 are remembered, so a request that
  was begun before and fails after that has no entry.
- A download begun by a frame inside another site's frame, which Chromium runs apart, finds no tab
  and is stopped. All tabs together may keep 20 files of 1 GiB each, as upstream.
- The browser of incognito and agents' own tabs closes with its last tab, not after 5 idle
  minutes. A profile's stays until the server stops, as upstream's context does.
- A crashed page's tab gets its new page when somebody next looks, not at once.
- One lock serves all profiles, where upstream waits per profile: while one is cleared (a slow
  close, a large directory), a tab of another profile waits to open.

## Talia only: a page that runs for a viewer

`GET /api/talia/page-picture` is gone since December 25, 2026: the native app draws pages itself. An app from before
says that a page with video, a frame or the like could not be drawn, until it has updated itself.

`GET /api/talia/page-live?thread=&page=&width=&height=&scale=&appearance=&background=`
(`render/live.rs`, a WebSocket) runs such a page for somebody who looks at it, in the same kind of
throwaway browser and proxy. Needs `orchestration:read`. The protocol is the preview stream's
(JPEG frames answered by `ack`; `mouse`, `wheel`, `key`, `text`, `selectMenu`), with `link`,
`chain` (a scroll nothing in the page took) and `cursor` of its own.

- The page is served with `Content-Security-Policy: sandbox allow-scripts allow-forms`, the web
  frame's sandbox. Its frame goes nowhere else, dialogs are turned down, no file is given, no
  download and no window.
- `data/live_page.js` runs in an isolated world with the only binding: trusted presses on links to
  the web, unused scrolls and the cursor. The page's scripts cannot call it.
- Copy and cut send what is selected to the viewer.
- 3 pages at once for everybody, a viewport of 4000 pixels at most, 5 minutes without input, 30
  minutes in all, 5 s for the page to take one input. The browser ends with the socket.
- Nothing is kept on the server; the client keeps what it shows, within a budget.
- Everything before the loop is raced against the socket closing, and the 30 minutes count from the
  first moment. While it sends, the route goes on hearing the page; only the newest picture and 64
  messages (8 MiB) wait. A `link` is passed once for a release or Enter, within 1 s of it.
- A stopping server waits for the pages to end their browsers.
- `&app=1` runs the document of an MCP app: the theme and cookie scripts of `talia-web`'s
  `mcp_app` (now public), the policy the server declared already in the document, and
  `data/live_app.js` as `window.parent`. What the app posts goes out as `app` messages (only with
  the secret of this session, so a frame inside the app says nothing), 1 MiB a message, 600 or
  8 MiB in 10 s; an `app` message in is dispatched as the parent's, as data, never as script. The
  route checks nothing of what an app asks: that is the viewer's, and `mcpApps.*`'s. A `size`
  message changes the viewport. Upstream's document bootstrap and proof are not used: the page
  has no frame, and its main frame goes nowhere.
- A fork's inherited page is named by the thread its item is of.

## Talia only: a person's tab out of sight

A person's `preview.open` with `reveal: false` is how the native app draws the page of a file.
Upstream has no such call: only its agents open tabs unrevealed. Such a tab:

- is none of an agent's: not listed by `preview_status`, not the one a call without a tab acts
  on, and not reached by its id;
- opens no tab: a window of its page is closed;
- is closed after 5 minutes with nobody watching, also when its client lost the answer that
  named it or quit without closing it;
- has an address under `/api/assets/` asked of this server itself, at the address it listens on:
  the client's own address for it may not be reachable from here.

Not tested: that a watched one is kept (the tests have no way to watch a tab of the sweep's
server).

## What surprised us

- A drawn page that asks for a loopback address at once can lose its tab: Chrome's
  local network check runs while the browser has not yet noted the page's arrival,
  and it kills the renderer ("bad IPC message, reason 262"), so the load never
  ends. Seen under load in `render/tests.rs`, which switches the check off there.
  Renders keep it on, as upstream's do. A drawing page enables `Inspector` and
  gives up at once when its tab crashes ("the page crashed"), not at the time limit;
  once a crash is heard, every further call to the page fails the same way. A live
  view whose tab crashed ends at once with "The page stopped answering.", as it did
  before after its 5 s limit.

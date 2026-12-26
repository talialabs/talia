# The browser and devices panels against the web app

Compared on 2026-12-23 with upstream `6deba9acf3` (`apps/web/src/browser/`,
`components/preview/`, `components/device/`). Marks, styles, picking and the
annotation's card are not listed. Paths are under `native/crates/`. The web's
own "desktop only" parts (find bar, DevTools, screenshot, recording and
annotating of a tab it hosts itself) do not apply to a server's tab. What a
tab in this computer's own web engine has and lacks is in `native.md`, "A tab
in this computer's web engine".

## Browser

| What | State | Ours |
|---|---|---|
| Back, forward, refresh or stop | same | `app/src/browser_view.rs:143` |
| Address field: select all, Escape, Enter, search engine | same | `app/src/app/browser.rs:613` |
| Address suggestions | same (neither has any) | |
| Open in system browser, on the address | same | `app/src/browser_view.rs:105` |
| Profile badge | same | `app/src/browser_extras_more.rs:227` |
| Float over chat | same | `app/src/browser_float_view.rs:20` |
| Menu: hard reload, device toolbar, appearance, zoom, profile, clear cookies and cache | same | `app/src/browser_extras_more.rs:97` |
| Zoom keys and "Reset zoom" | same | `app/src/app/shortcuts.rs:341` |
| Device sizes and their toolbar | same | `app/src/browser_extras_more.rs:164` |
| Colours (System, Light, Dark) | same | `app/src/browser_extras_more.rs:133` |
| Downloads | same | `app/src/browser_extras.rs:284` |
| A file the page cannot show | same | `app/src/browser_extras_more.rs:382` |
| A PDF of the project's files | missing: web draws it as a PDF, we show the headless browser's page | |
| Sign-ins (HTTP password) and file choosers | same | `app/src/browser_extras.rs:92`, `:225` |
| Profiles, new tab in a profile | same | `app/src/surfaces.rs:297` |
| Page dialogs and the select menu | same | `app/src/browser_view.rs:671`, `:725` |
| "This browser tab is closed", "not available" | same | `app/src/browser_view.rs:519` |
| Host needs `t3 browser setup` | same | `app/src/browser_view.rs` (`host`) |
| Page loaded but not drawn (10 s without a picture) | same | `app/src/app/browser.rs` (`send_due_size`) |
| Page that does not answer: Retry | same | `app/src/browser_view.rs:519` |
| Same page: "Open in system browser", error in words | same | `app/src/browser_view.rs` |
| Loading bar under the address row | same (ours does not move) | `app/src/browser_view.rs` |
| Empty tab: hero, "Open URL", local servers | same | `app/src/browser_view.rs:574` |
| Empty tab: "Recently used" and removing from it | same (kept per project of one machine; no time of the visit) | `client/src/browser/history.rs` |
| Empty tab: the project scripts' preview addresses among the servers | same (first in the list) | `app/src/browser_view.rs` (`empty`) |
| Tab favicon and title | same | `app/src/tabs_view.rs` |
| Tab menu: Duplicate | same | `app/src/tabs_view.rs` |
| Closed tab opened again | same | `app/src/app/tabs.rs:1069` |
| Tab lost to a server restart | same (opens again at its page, in its place) | `app/src/app/browser.rs` (`reopen_lost`) |
| Frames paused while the window is hidden | missing (no visible effect) | |
| Recording a server's tab | differs: we can, the web cannot; no list in either | `app/src/browser_view.rs:257` |
| Floating page: move, size, dock, close, stop recording | same | `app/src/browser_float_view.rs:174` |
| Floating page: in a window of its own | missing | `app/src/browser_float_view.rs:118` |
| Keys: toggle, address, refresh, zoom; find says unavailable | same | `app/src/app/shortcuts.rs:341` |
| Keys and paste to the page, Shift+Escape leaves | same | `app/src/app/browser.rs:1013` |
| Copy in the page | same | `app/src/app.rs:1668` |
| Mouse, wheel, right click to the page | same | `app/src/browser_view.rs:400` |
| Mouse thumb buttons go back and forward | same | `app/src/browser_view.rs` |
| Links opened in the app or outside | same | `app/src/app/links.rs:190` |
| The agent opens a page, popups | same | `app/src/app/browser.rs:325` |
| The agent's pointer | same | `app/src/browser_extras.rs:428` |
| Taking and releasing control | same | `app/src/browser_view.rs:297` |

## Devices

| What | State | Ours |
|---|---|---|
| Setup steps, agent access | same | `app/src/devices_view.rs:260` |
| Hosts, their updates and tool versions | same | `app/src/devices_view.rs:199`, `:769` |
| Device list, notices, diagnostics | same | `app/src/devices_view.rs:540`, `:678`, `:525` |
| Picture, touch, keys, input method | same | `app/src/devices_view.rs:1099` |
| "Input disconnected, reconnecting…" | same | `app/src/devices_view.rs:1061` |
| "Stream failed" and Reconnect | same | `app/src/devices_view.rs:1035` |
| Loading: "Step 1 of 2: open device", "Step 2 of 2: connect video" | same | `app/src/devices_view.rs` (`loading_step`) |
| "Waiting for device video…" after two silent seconds | differs: ours says the video was cut off and shows a picture a second | `client/src/devices/screen.rs` |
| Controls rail, screenshot, screen recording | same | `app/src/devices_view.rs:1265` |
| Device tools, fold and Duo controls | same | `app/src/devices_tools_view.rs`, `devices_fold_view.rs` |
| 3D phone, flat view, Magic Keyboard | missing on purpose: flat frame only | `app/src/devices_view.rs:1035` |
| Floating device preview | same | `app/src/browser_float_view.rs:229` |

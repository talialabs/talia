# Native app against the web app: rows 19, 23, 9, 64, 69, 67 (settings pages)

Upstream paths are under `apps/web/src`, ours under `native/crates`. Compared by reading, not by
running both. "Same" means the part and its words are there.

| Upstream file and part | Ours | Verdict |
| --- | --- | --- |
| 9 `keybindings.ts`: every `thread.*`, `chat.*` and `sidebar.toggle` command | app/src/app/shortcuts.rs | same |
| 19 `TimelineUserMessageRow.tsx`: "Edit from here" on a sent message | app/src/app/rewind.rs:193 | same |
| 19 `ChatOverlayHosts.tsx`: "Edit from here?" with the choice to revert files | app/src/rewind_view.rs, client/src/rewind.rs:15 | same |
| 19 `useTimelineRewind.ts`: unsupported provider, reconnect, interrupt first | client/src/rewind.rs:357, :368, :371 | same |
| 19 a message whose context cannot be put back into the field | client/src/rewind.rs:36 ("Rewind it in the web app.") | differs |
| 23 `SidebarProjectScopeMenu.tsx`: filter by project, search, add, settings | app/src/find_view.rs:45, :260 | same |
| 23 the same menu's environment filter | app/src/tidy_view.rs:147 (a menu of its own) | differs |
| 23 `searchThreads`: search inside messages, "You:" / "Agent:" excerpts | client/src/find.rs:15, app/src/find_view.rs:522 | same |
| 23 `ThreadSearchMatch.tsx`: why a thread matched ("Branch: …", "PR: …", "Project: …") | client/src/palette.rs (`hint`), app/src/palette_view.rs | same, without the marked letters |
| 23 the palette finds a thread by its linked pull request or issue ("PR: …", "Issue: …") | client/src/palette.rs gives none to the search | missing |
| 64 `AssistantSelectionToolbar.tsx`: "Ask in side chat" | app/src/quotes_view.rs:119 | same |
| 64 `useComposerSend.ts`: `/side`, `/btw` and why they are refused | app/src/app/forks/side/command.rs:22 | same |
| 64 `ChatView.tsx`: "Return to the main window to start a side chat." | none | no part: there is no popped out window here |
| 64 `ThreadRelationshipsControl.tsx`: the side chats and how many run | app/src/forks_view/side.rs:32 | same |
| 64 `SideThreadPane.tsx`: add to chat, delete, close, deleted notice | app/src/forks_view/side.rs:135, app/src/app/forks/side/delete.rs | same |
| 69 a link to a thread, a prompt link, what it says of an unknown model | app/src/app/outside.rs:364, :1010 | same |
| 69 a folder from the command line, an `.html` file, a second start | app/src/app/outside.rs:771, :795 | same |
| 69 `NewThreadLinkView.tsx`: clone or check out what the link names | app/src/app/outside/pull.rs | same |
| 69 its own page while a link opens ("Opening the link...", "This link is open") | notices instead of a page | differs |
| 69 `CommandPalette.tsx`: "Copy prompt link" (two) | app/src/app/palette.rs:672 | same |
| 69 `TimelineUserMessageRow.tsx:556, :1115`: "Copy prompt link" under a sent message | app/src/rows.rs:394 | same |
| 67 `IntegrationsSettings.tsx`: browser defaults, agent access, recordings | client/src/preferences.rs:1107-1323 | same |
| 67 browser profiles: add, rename, default, clear, remove | app/src/browser_settings_view.rs:228-505 | same |
| 67 `BrowserImportWizard.tsx`: take cookies from a real browser | app/src/app/browser_import.rs, app/src/browser_import_view.rs, client/src/browser_import.rs | same, but only into a profile of this computer's own web engine ([native-browser-import.md](native-browser-import.md)) |
| 67 `DeviceSourcesSettings.tsx`: sources, test, versions, SSH / Expo / Simlock hosts | app/src/device_settings_view.rs | same |
| 67 `SnapShotSettings.tsx`: enable, shortcut, sound, flash | app/src/snapshot_settings_view.rs:66, :222 | same |
| 67 "Include app text in snapshots", "Animate snapshots", "Play Whoosh / Click" | none | missing (B-snap's page) |
| 67 `SnapShotSetupDialog.tsx`: GNOME extension and helper steps, test capture | app/src/snapshot_settings_view.rs (the Mac's alone) | missing (B-snap's page) |

Same 21, differs 3, missing 3, no part 1.

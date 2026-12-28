# Native chat against upstream: links and chips, model picker, media viewer

Compared by reading upstream at `6deba9acf3` and the native app side by side; nothing here was
watched on a screen. Paths of ours are under `native/crates/app/src`. A difference of the framework
counts as "same" where the same can be done.

## Links and chips in a message (row 42, `ChatMarkdown.tsx`)

| Upstream | Ours | State |
| --- | --- | --- |
| Web link: opens here or in the browser, ⌘ for the browser | `links_view.rs:29` | same |
| Thread link as a chip, its card on hover | `links_view.rs:459` | same |
| Pull request and issue links, their cards on hover | `links_view.rs:204`, `:296` | same |
| Right-click menu of a link and of a file link | `app/link_menu.rs:64`, `link_menu_view.rs:10` | same |
| File named by a link or by inline code opens it | `links_view.rs:138` | same |
| File link drawn as a chip with the file's icon (`MarkdownFileLink`) | a plain link | differs |
| Code block: head, wrap, copy, run | `code_blocks_view.rs:467` | same |
| Mermaid diagram, large view | `code_blocks_view.rs` (`open_diagram`), in the picture viewer | same |
| Table and its copy menu | `code_blocks_view.rs:44` | same |
| Math | `rows.rs:433` (Rune's `math`) | same |
| Footnotes | `rows.rs:433` | same |
| GitHub alerts (`> [!NOTE]`): a label and a colour | `app/src/callouts.rs`, "★ Insight" blocks too | same |
| `<details>`/`<summary>`, closed until pressed | `client/src/details.rs`, `app/src/answer.rs` | same |
| Codex inline directives (file citation as a link, follow-up as its label) | `client/src/directives.rs` | same |
| `$skill` in an answer as a chip | a chip, for a skill the provider has (`events_view.rs`) | same |
| Quote link (`t3-citation:`) in an answer as a citation chip | a card, as in a sent message (`quotes_view.rs`) | same |
| Workflow run link opens the Workflows page | the page, at that run (`links_view.rs`) | same |
| Codex artifact template card | shown as written | missing |
| Task boxes pressed | files and pull requests only upstream | same |

## Model picker (row 44, `ProviderModelPicker*`, `ModelPickerContent.tsx`)

| Upstream | Ours | State |
| --- | --- | --- |
| Search over all providers, ranked | `model_picker_view.rs:102` | same |
| Favourites tab and star | `model_picker_view.rs:221` | same |
| Rail of providers, initials and accent, unready dimmed | `model_picker_view.rs:163` | same |
| Older models and backends folded | `model_picker_view.rs:402` | same |
| New and Unavailable badges, provider line | `model_picker_view.rs:254` | same |
| Update-required notices | `model_picker_view.rs:472` | same |
| Several models with Shift | `app/many.rs:129` | same |
| Previous/next provider and jump keys | `app/shortcuts.rs:625`, `:971` | same |
| Arrows, Enter, Escape in the search | `model_picker_view.rs:78` | same |
| The jump key written on each row | `model_picker_view.rs` (`lines`) | same |
| Provider's setup message and "Open provider setup" / "Set up X" | `model_picker_view.rs` (`setup`), `client/src/model_list/setup.rs` | same |
| "Add provider" under the rail | none | missing |
| Left (empty search) or Shift+Tab to the rail, Right from the rail back | Tab only | missing |
| A cut-off name in full on hover; tips on rail and star | none | missing |
| Model catalog refreshed when the list opens | none | missing |
| Effort column beside the list in the composer | a menu of its own | differs |
| Provider locked in a started thread without handoff support | not checked | differs |

## Picture and video viewer (row 49, `ExpandedImageDialog.tsx`, `MediaActions.tsx`)

| Upstream | Ours | State |
| --- | --- | --- |
| Over the window, Escape and empty press close | `viewer_view.rs:29` | same |
| Count, arrows, tiles | `viewer_view.rs:95`, `:351` | same |
| Zoom in/out/reset, pinch, a press doubles, a drag moves | `app/viewer/closer.rs`, `viewer_view.rs` (`zoomable`) | same |
| Arrows look around a zoomed picture | `app/viewer/closer.rs` | same |
| Copy, save, add to chat, draw on a draft | `viewer_view.rs:135` | same |
| Open original / in the file viewer | `viewer_view.rs:281` | same |
| "Could not be loaded" states | `viewer_view.rs:327` | same |
| Right-click: copy paths or URL, open, save, copy image | none in the viewer | missing |
| The picture's size in pixels in the bar | `viewer_view.rs` (`bar`) | same |
| Snapshot's accessibility text in place of the picture | none | missing |
| Video in the viewer and in an answer, with controls | in an answer and a message its own player (`player_view.rs`), with a full window; none in the viewer | same |

## Reply to a response (`client/src/reply.rs`, `app/src/app/reply.rs`)

As upstream: the button under an answer, the bar over the field, the `response` record with its
link in front of the words, the card of the sent reply. It is kept with the thread's draft and
goes with a stashed prompt. Differs: a queued or rewound message that replied brings the link back
as a chip among the words, not into the bar; the subagents named are those of the notices and
messages before the answer, without a message's own `delegatedCompletion`. Answers in the side
chat panel have no reply button.

## `/feedback` in a Codex thread

As `useComposerSend.ts`: the whole message `/feedback`, with a reason or without, calls
`provider.uploadFeedback` where the field shows a Codex account and nothing is attached. Nothing is
sent as a message, nothing else is sent until the answer is there, and a waiting reply stays. The
notice in the pill says how it went and copies the thread id.

The web app also writes the command and its answer into the timeline, for as long as the page is
open. The native app does not: the notice says the same and has the id.

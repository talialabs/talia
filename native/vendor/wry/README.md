# wry, whose pages open nothing by themselves

The crate [wry](https://github.com/tauri-apps/wry) 0.58.2 (MIT or Apache-2.0, see `LICENSE-MIT` and
`LICENSE-APACHE`), as crates.io has it. `[patch.crates-io]` in `native/Cargo.toml` puts it in place
of that one. talia uses it on macOS only (`crates/app/src/web_engine.rs`).

**Delete this folder and the `[patch]` when wry lets its caller say the first point below.** When the
version moves, copy the crate again and put these changes on it.

## What differs

- `src/wkwebview/mod.rs`: `javaScriptCanOpenWindowsAutomatically` is false, as on iOS. Without it a
  page opens tabs in the person's browser as it likes, with no press.
- `src/wkwebview/class/wry_web_view_ui_delegate.rs`: a page that asks for a window while its own is
  not on a screen gets none, where the program ended before.
- `src/wkwebview/class/wry_web_view_delegate.rs`: every message is handed on. One that is
  no text, or has half a sign in it (`"\ud800"`), is an empty one, and a frame without an address has `/`.
  The program ended before at the last two, and said nothing of others: a page could send them without end.
- `src/lib.rs` and `src/wkwebview/mod.rs`: `WebView::suspend_media`, for a page that runs on while it is hidden.
- `src/wkwebview/tab.rs` is new, and talia's: a tab of a browser, which says what a `WebView` keeps to itself
  (failures, questions of the page, sign-in, files) and answers later. `Cargo.toml` has the features of the
  `objc2` crates for it, `src/lib.rs` its name. Nothing of wry's uses it.
- `src/wkwebview/far.rs` is new and talia's as well: how such tabs get to `localhost` of another computer.
- `src/wkwebview/mark.rs` is new and talia's: an agent's pointer on the page of such a tab.
- What is for Android, Windows and Linux is gone from `src`, and from `Cargo.toml` the examples and
  what only tests need.
- `Cargo.toml` allows all warnings, as cargo does for a crate from the registry; `rustfmt.toml` keeps
  `cargo fmt --all` off this code.

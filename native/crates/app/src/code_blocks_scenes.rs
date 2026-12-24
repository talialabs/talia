//! Made-up data for the pictures of code blocks and tables.

use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{answer, item, show, thread_of, user};

const BLOCKS: &str = "The limit lives in one place:

```rust title=\"src/signal.rs\"
/// The signal sounds below this depth, and it keeps sounding until a reading above the limit arrives.
pub const LIMIT: f32 = 900.0;
```

```sh
cargo test -p signal -- --nocapture
```

```
a block that names no language
```
";

/// Code blocks with and without a language and a file name.
pub(crate) fn code(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Where is the limit?"),
        answer("answer", "r1", BLOCKS),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// The first block's long line runs on.
pub(crate) fn unwrapped(app: &mut App, dark: bool) {
    code(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_code_wrap("text:answer", 0);
    }
}

/// Words with no place to break: a long name, a hash, in a paragraph, a list and code in a line.
pub(crate) fn long_words(app: &mut App, dark: bool) {
    let word = "lantern".repeat(60);
    let hash = "0123456789abcdef".repeat(24);
    let link = format!("https://example.invalid/{}", "readings".repeat(40));
    let words = format!("{word}\n\n- {word}\n\nThe hash is `{hash}`.\n\n{link}\n");
    let items = vec![
        user("ask", "r1", "What is it called?"),
        answer("answer", "r1", &words),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

const TABLE: &str = "The readings of the night:

| Reading | Depth | Signal |
|---|---:|:---:|
| first | 912 | no |
| second | 884 | yes |
| third | 861 | yes |

The third one is the lowest.
";

/// A table with its button, and with `open` its menu.
pub(crate) fn table(app: &mut App, dark: bool, open: bool) {
    let items = vec![
        user("ask", "r1", "What did the sounding say?"),
        answer("answer", "r1", TABLE),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if open && let Some(main) = app.main_mut() {
        let source = TABLE.split("\n\n").nth(1).unwrap_or_default();
        main.open_table_menu("table:answer:0", source);
    }
}

/// A table with more columns than are drawn.
pub(crate) fn wide_table(app: &mut App, dark: bool) {
    let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
    let cells = |name: &str| (1..=200).map(|at| format!("{name}{at}")).collect();
    let wide = [
        line(cells("h")),
        line(vec!["---".to_owned(); 200]),
        line(cells("v")),
    ];
    let words = format!("All the gauges:\n\n{}", wide.concat());
    let items = vec![
        user("ask", "r1", "What did all the gauges say?"),
        answer("answer", "r1", &words),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// A table with more cells than are made at once.
pub(crate) fn long_table(app: &mut App, dark: bool) {
    let long: String = (1..=2100)
        .map(|at| format!("| {at} | mark {at} |\n"))
        .collect();
    let words = format!("Every sounding:\n\n| Number | Mark |\n| --- | --- |\n{long}");
    let items = vec![
        user("ask", "r1", "What did all the soundings say?"),
        answer("answer", "r1", &words),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// A long table in a list item and a wide one in a quote; the message asked has a wide one too.
pub(crate) fn nested_tables(app: &mut App, dark: bool) {
    let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
    let cells = |name: &str, columns| (1..=columns).map(|at| format!("{name}{at}")).collect();
    let wide = |columns| {
        [
            line(cells("h", columns)),
            line(vec!["---".to_owned(); columns]),
            line(cells("v", columns)),
        ]
    };
    let long: String = (1..=2100)
        .map(|at| format!("  | {at} | mark {at} |\n"))
        .collect();
    let quoted: String = (wide(200).iter()).map(|line| format!("> {line}")).collect();
    let words = format!(
        "Soundings by station:\n\n- North:\n\n  | Number | Mark |\n  | --- | --- |\n{long}\n{quoted}"
    );
    let items = vec![
        user("ask", "r1", &wide(130).concat()),
        answer("answer", "r1", &words),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

const LINKS: &str =
    "The limit is described in [the manual](https://manual.example.invalid/sounding), \
and the change is [in the pull request](https://github.com/talialabs/talia/pull/1). The code is in \
[signal.rs](src/signal.rs), and https://example.invalid/tides has the tide tables.
";

/// Links to the web, to GitHub and to a file.
pub(crate) fn links(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Where is it written down?"),
        answer("answer", "r1", LINKS),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

const FOOTNOTES: &str = "The sounding was taken twice[^old], and the second reading holds[^2].

The gauge was changed in the spring.

[^old]: The first came from the old gauge, see [the manual](https://manual.example.invalid/sounding).
[^2]: The second came from `gauge-2`.
";

/// An answer with two footnotes.
pub(crate) fn footnotes(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Which reading counts?"),
        answer("answer", "r1", FOOTNOTES),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

const CALLOUTS: &str = "Two things before you read the gauge.

> [!WARNING]
> The float sticks in frost.

`★ Insight ─────────`
The second reading is the one that counts.
`───────────────────`

> [!TIP]
> Tap the pipe first.
";

/// An answer with alerts and an insight.
pub(crate) fn callouts(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Anything to watch for?"),
        answer("answer", "r1", CALLOUTS),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

const DIAGRAM: &str = "How a reading reaches the signal:

```mermaid
flowchart LR
  A[Sounding] --> B{Below the limit?}
  B -->|yes| C[Signal]
  B -->|no| D[Wait]
```
";

/// A Mermaid block, and with `source` its code.
pub(crate) fn diagram(app: &mut App, dark: bool, source: bool) {
    let items = vec![
        user("ask", "r1", "How does it work?"),
        answer("answer", "r1", DIAGRAM),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if source && let Some(main) = app.main_mut() {
        main.toggle_diagram_source("text:answer", 0);
    }
}

/// A Mermaid block that says nothing a diagram could be drawn of.
pub(crate) fn wrong_diagram(app: &mut App) {
    let items = vec![
        user("ask", "r1", "How does it work?"),
        answer("answer", "r1", "```mermaid\nnot a diagram\n```\n"),
    ];
    show(
        app,
        false,
        thread_of(items, &[("r1", RunStatus::Completed)]),
    );
}

/// A block of a diff.
pub(crate) fn diff(app: &mut App, dark: bool) {
    let patch = "```diff
@@ -1,3 +1,3 @@
 pub struct Signal {
-    limit: 800,
+    limit: 900,
 }
```
";
    let items = vec![
        user("ask", "r1", "What changed?"),
        answer("answer", "r1", patch),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// A Mermaid block that is still being written.
pub(crate) fn arriving_diagram(app: &mut App) {
    let kind = Kind::Assistant {
        text: "```mermaid\nflowchart LR\n  A[Sounding] --> B[Signal]\n".into(),
        streaming: true,
    };
    let items = vec![
        user("ask", "r1", "How does it work?"),
        item("answer", "r1", Status::Running, kind),
    ];
    show(app, false, thread_of(items, &[("r1", RunStatus::Running)]));
}

/// The diagram of [`diagram`], shown large.
pub(crate) fn large_diagram(app: &mut App, dark: bool) {
    diagram(app, dark, false);
    let source = DIAGRAM.split("```mermaid\n").nth(1).unwrap_or_default();
    let source = source.trim_end_matches("```\n");
    if let Some(main) = app.main_mut() {
        main.set_large_diagram(Some(source.to_owned()));
    }
}

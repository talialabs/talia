//! Made-up data for the pictures of code blocks and tables.

use talia_native_client::thread::RunStatus;

use crate::app::App;
use crate::scenes::{answer, show, thread_of, user};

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

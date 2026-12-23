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

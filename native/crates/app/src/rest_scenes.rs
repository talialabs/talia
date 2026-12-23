//! Made-up comments on lines (`scenes.rs`): a sent message that took one along, and the card of a
//! chip in the message field.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::thread::{Kind, RunStatus};

use crate::app::App;
use crate::diff_scenes;
use crate::scenes::{answer, show, thread_of, user};

/// A sent message with a comment on two lines, and its answer.
pub(crate) fn sent(app: &mut App, dark: bool) {
    let words = "[signal.rs L1 to L2](t3-context://v1/review-comment/review-comment_c1) Make this a setting.";
    let mut said = user("ask", "r1", words);
    if let Kind::User { context, .. } = &mut Arc::make_mut(&mut said).kind {
        *context = json!({"version": 1, "records": [{
            "version": 1, "contextId": "review-comment_c1", "kind": "review-comment",
            "label": "signal.rs L1 to L2", "sectionId": "branch", "sectionTitle": "Branch changes",
            "filePath": "src/signal.rs", "rangeLabel": "+1 to +2",
            "text": "Why 900 metres?", "fenceLanguage": "diff",
            "diff": "@@ -0,0 +1,2 @@\n+/// The visibility under which the signal sounds, in metres.\n+const LIMIT: u32 = 900;",
        }]});
    }
    let items = vec![said, answer("done", "r1", "It is `signal.limit` now.")];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// A press on the chip of a comment that waits in the message field.
pub(crate) fn peek(app: &mut App) {
    diff_scenes::commented(app);
    let Some(main) = app.main_mut() else { return };
    main.keep_reviewing();
    main.cancel_line_comment();
    let link = main.draft.pills().next().map(|(_, link)| link.to_owned());
    if let Some(link) = link {
        main.open_comment(&link, [520.0, 760.0]);
    }
}

/// The list while ⌘ or Control is held: each row's keys where its time stood.
pub(crate) fn jump_keys(app: &mut App, dark: bool) {
    sent(app, dark);
    app.show_jump_hints();
}

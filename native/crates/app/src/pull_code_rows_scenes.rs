//! A pull request with a conversation longer than what the host sent, for pictures and tests.

use crate::app::App;
use crate::app::pull_code::Tab;
use crate::{pull_code_scenes, pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[("pull-code-long", |app| long(app, false))];

pub(crate) fn long(app: &mut App, dark: bool) {
    pulls_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.keep_preference("diffFilesCollapsed", false.into());
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let first = entries.find(|one| one.number == 44).cloned();
    let Some(first) = first else { return };
    main.select_pull(&first);
    let mut activity = pull_code_scenes::lines_activity();
    // One with a next page on the host, and one whose rest is only seen there.
    activity["reviewThreads"][0]["commentCount"] = 3.into();
    activity["reviewThreads"][0]["nextCommentsCursor"] = "next-1".into();
    activity["reviewThreads"][1]["commentCount"] = 4.into();
    activity["reviewThreads"][1]["comments"][0]["url"] =
        "https://github.com/Harbour/Lighthouse/pull/44#discussion_r2".into();
    scenes::answer_pull(main, &pull_code_scenes::lines_detail(), &activity);
    main.choose_pull_tab(Tab::Code);
    pull_code_scenes::answer(main);
}

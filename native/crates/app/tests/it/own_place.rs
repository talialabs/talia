//! A dialog of a thread or a page is not over another one, and comes back with what was typed.

use rune::{Runtime, TextEdit};
use talia_native::app::issues::IssueViews;
use talia_native::app::pages::Page;
use talia_native::app::{App, Main};
use talia_native_client::Action;

use crate::viewer::settings_by_menu;
use crate::window::{actions, main_of};
use crate::{scene, settle};

fn change(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Main)) {
    runtime.update(|app, _| change(app.main_mut().expect("the main screen")));
    settle(runtime);
}

fn open(runtime: &Runtime<App>) -> String {
    let open = main_of(runtime).thread_id();
    open.expect("a thread").to_owned()
}

/// Another thread than the open one.
fn other(runtime: &Runtime<App>) -> String {
    let open = open(runtime);
    let threads = &main_of(runtime).view.shell.threads;
    let other = threads.iter().find(|one| one.id != open);
    other.expect("another thread").id.clone()
}

fn asked(runtime: &Runtime<App>, method: &str) -> usize {
    let calls = actions(runtime).iter();
    calls
        .filter(|one| matches!(one, Action::Call { call, .. } if call.method == method))
        .count()
}

#[test]
fn a_dialog_waits_with_its_thread() {
    type Typed = fn(&Main) -> Option<String>;
    let dialogs: [(&str, &str, Typed); 3] = [
        ("link-pull", "link-pull-dialog", |main| {
            Some(main.link_dialog()?.reference.text.to_string())
        }),
        ("start-checkout", "pull-dialog", |main| {
            Some(main.checkout_dialog()?.field.text.to_string())
        }),
        ("plan-save", "plan-save-dialog", |main| {
            Some(main.plan_save()?.path.text.to_string())
        }),
    ];
    for (name, dialog, typed) in dialogs {
        let mut runtime = scene(name);
        assert!(runtime.find(dialog).is_some(), "{name}");
        let before = typed(main_of(&runtime));
        assert!(before.is_some(), "{name}");
        let (of, other) = (open(&runtime), other(&runtime));
        change(&mut runtime, |main| main.open_thread(&other));
        assert!(runtime.find(dialog).is_none(), "{name}");
        assert_eq!(typed(main_of(&runtime)), None, "{name}");
        // Nor does it come when the settings close over that thread.
        settings_by_menu(&mut runtime);
        change(&mut runtime, Main::close_settings);
        assert!(runtime.find(dialog).is_none(), "{name}");
        change(&mut runtime, |main| main.open_thread(&of));
        assert!(runtime.find(dialog).is_some(), "{name}");
        settings_by_menu(&mut runtime);
        assert!(runtime.find(dialog).is_none(), "{name}");
        change(&mut runtime, Main::close_settings);
        assert!(runtime.find(dialog).is_some(), "{name}");
        assert_eq!(typed(main_of(&runtime)), before, "{name}");
    }
}

#[test]
fn nothing_is_done_from_another_thread() {
    let mut runtime = scene("link-pull");
    let (of, other) = (open(&runtime), other(&runtime));
    change(&mut runtime, |main| main.open_thread(&other));
    let before = asked(&runtime, "orchestration.dispatchCommand");
    change(&mut runtime, Main::submit_link);
    assert_eq!(asked(&runtime, "orchestration.dispatchCommand"), before);
    // That thread has its own dialog, and the first one keeps its words.
    change(&mut runtime, Main::open_link_dialog);
    let words = |runtime: &Runtime<App>| {
        let dialog = main_of(runtime).link_dialog().expect("the dialog");
        dialog.reference.text.to_string()
    };
    assert_eq!(words(&runtime), "");
    change(&mut runtime, |main| main.open_thread(&of));
    assert_eq!(words(&runtime), "#63");

    let mut runtime = scene("start-checkout");
    let other = self::other(&runtime);
    change(&mut runtime, |main| {
        main.open_thread(&other);
        main.confirm_checkout(false);
    });
    assert_eq!(asked(&runtime, "git.preparePullRequestThread"), 0);
}

#[test]
fn a_dialog_waits_with_its_page() {
    let mut runtime = scene("issue-picker");
    change(&mut runtime, |main| {
        main.issue_links.query.replace_text("oil".to_owned());
    });
    assert!(runtime.find("issue-link-picker").is_some());
    change(&mut runtime, |main| main.open_page(Page::Pulls));
    assert!(runtime.find("issue-link-picker").is_none());
    let threads = &main_of(&runtime).view.shell.threads;
    let thread = threads.first().expect("a thread").id.clone();
    let links = asked(&runtime, "orchestration.dispatchCommand");
    change(&mut runtime, |main| main.link_picked(&thread));
    assert_eq!(asked(&runtime, "orchestration.dispatchCommand"), links);
    change(&mut runtime, |main| main.open_page(Page::Issues));
    assert!(runtime.find("issue-link-picker").is_some());
    assert_eq!(main_of(&runtime).issue_links.query.text, "oil");

    change(&mut runtime, |main| {
        main.stop_picking_thread();
        main.name_view::<IssueViews>(false);
        main.issues.views.name = TextEdit::new("Mine");
    });
    assert!(runtime.find("view-dialog").is_some());
    change(&mut runtime, |main| main.open_page(Page::Pulls));
    assert!(runtime.find("view-dialog").is_none());
    change(&mut runtime, |main| main.open_page(Page::Issues));
    assert!(runtime.find("view-dialog").is_some());
    assert_eq!(main_of(&runtime).issues.views.name.text, "Mine");
}

/// The files are those of one folder, but they open beside the thread that is open.
#[test]
fn go_to_file_ends_with_its_thread_also_in_the_same_folder() {
    let mut runtime = scene("start-checkout");
    let mut threads = main_of(&runtime).view.shell.threads.iter();
    let one = threads.next().expect("a thread").clone();
    let mut same = threads.filter(|two| two.cwd == one.cwd);
    let two = same.next().expect("another in its folder").id.clone();
    change(&mut runtime, |main| main.open_thread(&one.id));
    change(&mut runtime, Main::open_picker);
    assert!(main_of(&runtime).picker().is_some());
    change(&mut runtime, |main| main.open_thread(&two));
    assert!(main_of(&runtime).picker().is_none());
}

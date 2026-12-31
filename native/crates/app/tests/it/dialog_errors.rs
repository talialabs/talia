//! Why something was refused is whole on its dialog, on as many lines as it needs.

use talia_native::issues_scenes;
use talia_native_client::Refusal;

use crate::pulls::press;
use crate::{scene, settle};

const WHY: &str = "Pull request not found. Check the PR number or URL and try again. The account \
                   keeper was used for the host. If another account can see it, pick that account \
                   for this project in Settings, then try again.";

#[test]
fn why_a_checkout_was_refused_stays_on_its_dialog() {
    let mut runtime = scene("start-checkout");
    press(&mut runtime, "pull-local");
    let main = runtime.state.main_mut().expect("the main screen");
    let refusal = Refusal {
        tag: "GitCommandError".to_owned(),
        text: WHY.to_owned(),
    };
    issues_scenes::answer(main, "git.preparePullRequestThread", Err(refusal));
    settle(&mut runtime);

    let all = runtime.elements();
    let card = { all.iter() }.find(|one| one.key.as_deref() == Some("pull-dialog"));
    let card = card.expect("the dialog").rect;
    let words = { all.iter() }.find(|one| {
        one.path.contains("pull-dialog-error") && { one.text.as_deref() }
            .is_some_and(|text| text.contains("keeper was used"))
    });
    let words = words.expect("the reason").rect;
    // x, y, width, height.
    assert!(words[0] >= card[0], "{words:?} {card:?}");
    assert!(
        words[0] + words[2] <= card[0] + card[2],
        "{words:?} {card:?}"
    );
    assert!(words[3] > 30.0, "one line: {words:?}");
}

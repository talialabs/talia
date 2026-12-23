//! Stacks on the page of all pull requests: the folded row, and the "2/3" of a single one.

use rune::Runtime;
use talia_native::app::App;
use talia_native::issues_scenes::answer;
use talia_native::pull_stack_scenes;

use crate::pulls::{asked, press, row, says};
use crate::window::main_of;
use crate::{scene, settle};

const FOLD: &str = "pull-stack-fold:github.com:Harbour/Lighthouse#stack7";
const BADGE: &str = "pull-stack-badge:github.com:Harbour/Lighthouse#44";

fn scened() -> Runtime<App> {
    scene("pulls-stacks")
}

#[test]
fn two_shown_layers_fold_into_one_row_that_lists_them_when_pressed() {
    let mut runtime = scened();
    assert!(says(&runtime, "Stack of 2 pull requests from #40"));
    assert!(runtime.find(&row(40)).is_none());
    assert!(runtime.find(&row(42)).is_none());
    press(&mut runtime, FOLD);
    assert!(runtime.find(&row(40)).is_some());
    assert!(runtime.find(&row(42)).is_some());
    // A layer is shown beside, and the stack stays open.
    press(&mut runtime, &row(42));
    assert_eq!(main_of(&runtime).pulls.chosen().expect("one").number, 42);
    assert!(runtime.find(&row(40)).is_some());
    press(&mut runtime, FOLD);
    assert!(runtime.find(&row(42)).is_none());
}

#[test]
fn a_single_layer_s_stack_is_read_when_its_list_is_opened_and_a_layer_of_it_opens() {
    let mut runtime = scened();
    assert!(says(&runtime, "View stack #9, layer 2 of 3"));
    assert!(asked(&runtime, "pullRequests.stack").is_empty());
    press(&mut runtime, BADGE);
    assert!(says(&runtime, "Loading stack…"));
    let asks = asked(&runtime, "pullRequests.stack");
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0]["number"], 44);
    // Opening the list is not opening the pull request under it.
    assert!(main_of(&runtime).pulls.chosen().is_none());
    let main = runtime.state.main_mut().expect("main");
    answer(main, "pullRequests.stack", Ok(pull_stack_scenes::stack()));
    settle(&mut runtime);
    assert!(says(&runtime, "#45 Show since when it is lit, Open"));
    assert!(says(&runtime, "Synced just now"));
    press(&mut runtime, "pull-stack-pop-layer:43");
    assert_eq!(main_of(&runtime).pulls.chosen().expect("one").number, 43);
    assert!(runtime.find("pull-menu").is_none());
}

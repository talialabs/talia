//! Every control of every screen is pressed, and each must change something or be marked
//! disabled. The screens are those of the made-up data, with what a press opens followed one step
//! further (menus, popovers, the rows of a fold).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Mutex;

use std::time::Instant;

use rune::a11y::AriaCurrent;
use rune::{ElementInfo, Env, Pick, Runtime};
use talia_native::app::pill::About;
use talia_native::app::settings::Page;
use talia_native::app::{App, Server};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};

use crate::{FRAME, is_long, settle};

const CONTROLS: [&str; 8] = [
    "button",
    "tab",
    "menuitem",
    "menuitemradio",
    "menuitemcheckbox",
    "option",
    "checkbox",
    "radio",
];

/// A row of the conversation that is scrolled up under the header, where a press hits the header.
fn under_the_header(element: &ElementInfo) -> bool {
    let [_, y, _, height] = element.rect;
    element.path.contains("/timeline/rows/") && y + height / 2.0 < 44.0
}

/// What comes up over a page: the cards of a link or an issue while the pointer rests on it, and the
/// lists of a page, such as a pull request's labels or people, those of the Diff tab, the card's
/// other repositories and those of the message field, which stand over it. A control whose middle lies under such a list ("Comment on this line", "Copy
/// file path") is not in reach while it is open: a press between its rows ends at the list. The
/// scenes without a list press it.
/// The list of `/`, `$`, `@` and `#` is the upper part of the message field and lies over the last
/// answer's buttons.
/// So do the card of a pull request's size, which lies over the button of its row and the next one's,
/// and that of a part of a bar of the limits, which lies over the bar below: both keep a press.
/// So do the lists over the field of a new thread, such as that of its refs.
/// So do the tools of a device, which lie over the buttons beside its screen where the pane is
/// narrow, as in the web app (`DeviceWorkspace.tsx`).
/// So do the two branches of a commit, which float over its dialog.
/// And so does every list with a search field of its own (`talia_native_parts::searched`), whose panel
/// has a key that ends in [`A_LIST`].
const OVER_THE_PAGE: [&str; 17] = [
    "link-card-card",
    "issue-card-card",
    "pull-size-card-card",
    "usage-segment-card-card",
    "pick-menu",
    "diff-menu",
    "issue-menu",
    "issue-submenu",
    "pull-menu",
    "pull-submenu",
    "views-menu",
    "repositories-picker",
    "suggestions",
    "device-tools",
    "menu",
    "draft-menu",
    "commit-branches",
];

const A_LIST: &str = "-content";

/// Whether one of them lies over it. A press there hits what lies on top, and a pointer that goes
/// round a card has left the row the card belongs to, which closes the card.
fn under_what_came_up(all: &[ElementInfo], element: &ElementInfo) -> bool {
    let [x, y, width, height] = element.rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    { all.iter() }
        .filter(|one| !one.exiting && !element.path.starts_with(&one.path))
        .filter(|one| {
            { one.key.as_deref() }
                .is_some_and(|key| OVER_THE_PAGE.contains(&key) || key.ends_with(A_LIST))
        })
        .any(|card| {
            let [left, top, width, height] = card.rect;
            x >= left && x < left + width && y >= top && y < top + height
        })
}

pub(crate) fn controls(runtime: &Runtime<App>) -> Vec<ElementInfo> {
    let all = runtime.elements();
    { all.iter() }
        .filter(|element| {
            CONTROLS.contains(&element.role)
                && !element.exiting
                && !element.inert
                && element.rect[2] > 0.0
                && element.rect[3] > 0.0
                && !under_the_header(element)
                && !under_what_came_up(&all, element)
        })
        .cloned()
        .collect()
}

pub(crate) fn name(element: &ElementInfo) -> String {
    let name = element.accessible_name.clone().unwrap_or_default();
    format!("{} {name:?}", element.role)
}

/// Where it is and what it is, which a fresh start of the same screen repeats.
fn place(element: &ElementInfo) -> (String, String) {
    (element.path.clone(), name(element))
}

/// All that a press can change: what is on the screen and what was asked of the servers and of the
/// Talia Connect account. The list
/// has the threads of all of them, so a press there can be for one that is not in front. A message
/// that a window covers is marked in the list as not sent, and what is added to it after that
/// changes only its words.
fn seen(runtime: &Runtime<App>) -> String {
    let mut seen = String::new();
    for element in runtime.elements() {
        if element.exiting || element.role == "tooltip" {
            continue;
        }
        let [x, y, w, h] = element.rect.map(f32::round);
        writeln!(
            seen,
            "{} {:?} {:?} {} {x} {y} {w} {h} {}",
            element.role, element.accessible_name, element.text, element.disabled, element.opacity
        )
        .expect("a string takes it");
    }
    // What is chosen, checked or open, which the list above does not say.
    for (_, node) in runtime.accessibility_tree().nodes {
        writeln!(
            seen,
            "{:?} {:?} {:?}",
            node.is_selected(),
            node.toggled(),
            node.is_expanded()
        )
        .expect("a string takes it");
    }
    // Every server whose threads are in the list, not only those saved as machines: a request to one
    // that is left out here looks like a press that did nothing.
    let parked = runtime.state.machines.every_parked_by_id();
    let others = parked.map(|(_, main)| main);
    for main in runtime.state.main().into_iter().chain(others) {
        if let Server::Scripted(actions) = &main.server {
            writeln!(seen, "asked {}", actions.len()).expect("a string takes it");
        }
        if let Some(thread) = main
            .thread_id()
            .filter(|thread| main.unsent_mark(thread, true))
        {
            writeln!(seen, "not sent {:?}", main.own_words(thread)).expect("a string takes it");
        }
    }
    let account = runtime.state.asked_of_no_account();
    writeln!(seen, "asked the account {account:?}").expect("a string takes it");
    seen
}

fn focused(runtime: &Runtime<App>) -> Option<String> {
    { runtime.elements().into_iter() }
        .find(|element| element.focused)
        .map(|element| element.path)
}

/// Whether it is the one of its group that is already chosen, so that a press need not do anything.
pub(crate) fn chosen(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    { runtime.accessibility_tree().nodes.into_iter() }.any(|(_, node)| {
        node.label() == element.accessible_name.as_deref()
            && (format!("{:?}", node.toggled()) == "Some(True)"
                // The tab that is shown already, and so the row of a list that is shown.
                || matches!(element.role, "tab" | "button") && node.is_selected() == Some(true)
                // The entry whose list is open beside the menu already.
                || element.role == "menuitem" && node.is_expanded() == Some(true)
                // The step of a window that one is at, which the web app lets one press, too.
                || node.aria_current() == Some(AriaCurrent::Step))
    })
}

/// Whether it is the row, in a list of search results, of the thread that is open already.
fn open_already(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    if element.role != "option" {
        return false;
    }
    let row = element.accessible_name.as_deref().unwrap_or_default();
    // Its tab stands where the heading would.
    let tab = { runtime.elements().into_iter() }
        .find(|one| one.role == "tab" && one.path.contains("/thread-tab:") && chosen(runtime, one))
        .and_then(|one| one.accessible_name);
    { runtime.elements().into_iter() }
        .filter(|one| one.role == "heading")
        .filter_map(|one| one.accessible_name)
        // The heading's name begins with the project's sign.
        .filter_map(|name| name.split_once(' ').map(|(_, title)| title.to_owned()))
        .chain(tab)
        .any(|title| row.starts_with(&title))
}

/// Whether it is the grip of a block of the details card, which is dragged, or picked up by Space
/// or Enter: a click does nothing, as in the web app (`ThreadDetailsBlocks.tsx`). It shows only while
/// the pointer is on the card, so where the pointer was there already not even that changes. The
/// grip of a queued message only drags too.
fn only_drags(element: &ElementInfo) -> bool {
    element.key.as_deref() == Some("grip")
        && ["/block-", "/queue-rows/"]
            .iter()
            .any(|place| element.path.contains(place))
}

/// Whether it is a part of a bar of the limits whose card is open already, by the pointer that
/// rests on it: a press pins that card, which then stays when the pointer goes, and draws it as it
/// was. A press on the part whose card a press opened has to close it.
fn pins_a_card(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    element
        .key
        .as_deref()
        .is_some_and(|key| key.starts_with("usage-limit-"))
        && { runtime.state.main() }
            .and_then(|main| main.usage_segment())
            .is_some_and(|(_, pressed)| !pressed)
        && { runtime.accessibility_tree().nodes.into_iter() }.any(|(_, node)| {
            node.label() == element.accessible_name.as_deref() && node.is_expanded() == Some(true)
        })
}

/// Whether it is a step of an open file's path for which the tree has nothing left to do. A step
/// brings the tree up beside its file and opens its folder there, with those above it. The tree
/// stands there from the start with the folders above the file open, and then a press changes
/// nothing. Where the file's own tree is hidden, or one of these folders is closed, it has to do
/// something: a folder that is not listed yet is asked for.
fn shown_in_the_tree(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    let Some((head, step)) = element.path.split_once("/file-steps/") else {
        return false;
    };
    // What the head of the file and its tree are both in.
    let head = head.strip_suffix("/file-head-line").unwrap_or(head);
    let tab = head.strip_suffix("file-head");
    // A key with a slash stands escaped in a path, with `#!` before it.
    let step = match step.strip_prefix("#!") {
        Some(escaped) => escaped.replace("%2F", "/").replace("%25", "%"),
        None => step.to_owned(),
    };
    let folder = { step.strip_prefix("step:") }.and_then(|step| step.strip_suffix("/step"));
    let Some((tab, folder)) = tab.zip(folder) else {
        return false;
    };
    let up = { runtime.elements().into_iter() }.any(|one| {
        !one.exiting && one.key.as_deref() == Some("files-head") && one.path.starts_with(tab)
    });
    let Some(main) = runtime.state.main() else {
        return false;
    };
    let open = main.panes().into_iter().any(|pane| {
        let open = main.with_pane(pane, |main| {
            tab.contains(&format!("/{}/", main.pane_key()))
                && main.tree().is_some_and(|tree| tree.has_open(folder))
        });
        open == Some(true)
    });
    up && open
}

/// Whether it goes back to the list of the subagents and that stands beside it already, as it does once
/// the subagent was moved to a tab.
fn list_is_beside(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    let goes_back = matches!(element.key.as_deref(), Some("linked-back" | "agent-back"));
    goes_back && { runtime.elements().into_iter() }
        .any(|one| !one.exiting && name(&one) == "tab \"Subagents\"" && chosen(runtime, &one))
}

/// Whether it leads to the start of the settings and that is open already. Many screens show it, and
/// which of them presses the button differs from run to run.
fn start_is_open(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    let main = runtime.state.main();
    element.key.as_deref() == Some("open-settings")
        && main.is_some_and(|main| {
            main.settings_page() == Some(Page::Home) && main.settings_about().is_none()
        })
}

/// Whether it goes from a project to the list of projects while the server has not answered: until then
/// both pages only say "Loading…". Many screens have a way to a project's settings.
fn both_are_loading(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    element.key.as_deref() == Some("settings-back") && { runtime.state.main() }.is_some_and(
        |main| {
            main.settings_page() == Some(Page::Projects)
                && main.settings_about().is_none()
                && main.project_page().is_some()
                && !main.server_config().loaded()
        },
    )
}

/// Whether it scrolls to an approval that is in sight already and stands open in the pill.
fn approval_is_in_sight(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    let scrolls = { element.accessible_name.as_deref() }
        .is_some_and(|name| name.ends_with(". Scroll to approval"));
    let Some(main) = runtime.state.main().filter(|_| scrolls) else {
        return false;
    };
    main.panes().into_iter().any(|pane| {
        let there = main.with_pane(pane, |main| {
            let Some((shown, item)) = main.pill_approval() else {
                return false;
            };
            let at = main.rows.iter().position(|row| row.row.key() == item.id);
            element.path.contains(&format!("/{}/", main.pane_key()))
                && shown.count == 1
                && main.pill_is_open(About::Approval)
                && at.is_some_and(|at| main.navigate.seen.contains(&at))
        });
        there == Some(true)
    })
}

/// Whether it is the row of a question whose own field has the keyboard already, where the row leads: as
/// after "Move to tab", which brings it there. With the keyboard anywhere else, in the field of another
/// question too, a press has to bring it.
fn answer_has_the_keyboard(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    if element.key.as_deref() != Some("question-waits") {
        return false;
    }
    let Some(at) = focused(runtime) else {
        return false;
    };
    if let Some((_, side)) = element.path.split_once("/side-pane-") {
        let thread = side.split('/').next().unwrap_or_default();
        return at.contains(&format!("/side-field-{thread}/"));
    }
    let Some(main) = runtime.state.main() else {
        return false;
    };
    main.panes().into_iter().any(|pane| {
        let here = main.with_pane(pane, |main| {
            let pane = format!("/{}/", main.pane_key());
            element.path.contains(&pane) && at.contains(&pane)
        });
        here == Some(true) && at.contains("/pill-answer/")
    })
}

/// Whether a reason is given for it. One for a control by itself holds after a press of another
/// one too: which of the screens presses it, and after what, differs from run to run.
fn is_expected(screen: &str, control: &str) -> bool {
    let here = { EXPECTED_ON.iter() }.filter(|(of, ..)| *of == screen);
    let here = here.map(|(_, expected, _)| *expected);
    { EXPECTED.iter() }
        .map(|(expected, _)| *expected)
        .chain(here)
        .any(|expected| {
            control.strip_prefix(expected).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(" after ") && !expected.contains(" after ")
            })
        })
}

/// Whether a second press of the same button only says again what is wrong, as a form does with a
/// field that is still empty.
fn says_again(runtime: &Runtime<App>, parent: Option<&ElementInfo>, element: &ElementInfo) -> bool {
    parent.is_some_and(|parent| name(parent) == name(element))
        && runtime.elements().iter().any(|one| one.role == "alert")
}

/// Where a press of it lands: in the middle of what is seen of it, as `try_click` has it.
fn spot(runtime: &Runtime<App>, element: &ElementInfo) -> (f32, f32) {
    let [x, y, width, height] = element.visible;
    let (right, bottom) = runtime.viewport();
    let middle = |from: f32, size: f32, end: f32| (from.max(0.0) + (from + size).min(end)) / 2.0;
    (middle(x, width, right), middle(y, height, bottom))
}

/// Whether a notice, the open report box or the pill over the message field lies over the place where
/// a pointer would press it.
fn is_covered(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    let (x, y) = spot(runtime, element);
    // What takes the press is asked. The pill measures itself in a box far wider than it is, and
    // over the whole chat lies an empty layer that lets every press through.
    let pill = "/pill-place/";
    let takes = runtime.element_at_with(x, y, Pick::new().interactive(true));
    if !element.path.contains(pill) && takes.is_some_and(|top| top.path().contains(pill)) {
        return true;
    }
    let all = runtime.elements();
    // The second: those of a server that is not in front.
    let over = ["#0/notices/", "#0/notices:", "/report-box"];
    over.iter().any(|over| {
        !element.path.contains(over)
            && all.iter().any(|one| {
                let [left, top, width, height] = one.rect;
                one.path.contains(over)
                    && !one.exiting
                    && (left..left + width).contains(&x)
                    && (top..top + height).contains(&y)
            })
    })
}

/// Whether all of it lies outside the window, as most rows of a long list do: no pointer reaches it.
/// The page of the licences has hundreds of these, and to open the page anew for each only to
/// find that out took longer than any other screen.
fn off_the_window(runtime: &Runtime<App>, element: &ElementInfo) -> bool {
    let [x, y, width, height] = element.rect;
    // Not `SIZE`: a small interface font has more room in the same window.
    let (right, bottom) = runtime.viewport();
    x >= right || y >= bottom || x + width <= 0.0 || y + height <= 0.0
}

/// Presses it and says whether anything came of it; none when a pointer cannot reach it, as with a
/// row that is scrolled away or one that something lies over.
fn press(runtime: &mut Runtime<App>, element: &ElementInfo) -> Option<bool> {
    if is_covered(runtime, element) {
        return None;
    }
    drop(runtime.take_copy_request());
    drop(runtime.take_url_requests());
    let before = seen(runtime);
    let focus = focused(runtime);
    runtime.try_click(&element.path).ok()?;
    settle(runtime);
    let asked = runtime.take_copy_request().is_some()
        || !runtime.take_url_requests().is_empty()
        || !runtime.take_path_requests().is_empty()
        || runtime.file_dialog().is_some();
    // The press itself gives the control the keyboard: that is not its doing.
    let moved = focused(runtime).filter(|now| *now != element.path && Some(now) != focus.as_ref());
    Some(asked || moved.is_some() || seen(runtime) != before)
}

/// Whether nobody has pressed this control yet: most screens share most of theirs, and a press
/// costs a new window. The same name at another place is another control.
fn first_to_press(taken: &Mutex<BTreeSet<String>>, control: &ElementInfo) -> bool {
    let [x, y, ..] = control.rect.map(f32::round);
    taken
        .lock()
        .expect("no walk fails while it holds this")
        .insert(format!("{} {x} {y}", name(control)))
}

thread_local! {
    /// How long the screen of this thread has stood.
    static LATER: Cell<i64> = const { Cell::new(0) };
}

/// Lets a second go by on both clocks, the app's and the window's: a question does not take a
/// press that follows it at once, so that a double click cannot answer it.
fn stand(runtime: &mut Runtime<App>) {
    LATER.set(LATER.get() + 1_000);
    runtime.frame(1.0);
    settle(runtime);
}

/// One screen of the made-up data, as often as it is wanted.
struct Screens {
    screen: &'static str,
}

impl Screens {
    fn open(&self) -> Runtime<App> {
        let folder = crate::scene_folder();
        let host = host_with(Store::new(folder), || scenes::NOW + LATER.get());
        let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
        // What counts is where the screen comes to rest. The frames until then were most of the
        // walk's time, and a sign that never rests looked like the doing of every press.
        runtime.set_system_reduced_motion(true);
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(scene, _)| *scene == self.screen)
            .expect("a scene");
        fill(&mut runtime.state);
        settle(&mut runtime);
        stand(&mut runtime);
        runtime
    }

    /// The screen after a press of `parent`, and the control at `place` in it.
    fn find(
        &self,
        parent: Option<&ElementInfo>,
        wanted: &ElementInfo,
    ) -> Option<(Runtime<App>, ElementInfo)> {
        let mut runtime = self.open();
        if let Some(parent) = parent {
            runtime.try_click(&parent.path).ok()?;
            settle(&mut runtime);
            stand(&mut runtime);
        }
        let found = controls(&runtime)
            .into_iter()
            .find(|found| place(found) == place(wanted))?;
        Some((runtime, found))
    }
}

/// Where many controls do the same: every key of the app has a row of the same few, and a picker
/// has a hundred icons. The first ones speak for all.
const CROWDS: [(&str, usize); 3] = [
    ("/keybinding-table/", 12),
    ("/group-icon-pane/", 6),
    ("/group-emoji-pane/", 6),
];

/// Whether enough of its crowd have been counted.
fn one_too_many(counted: &mut BTreeMap<&'static str, usize>, control: &ElementInfo) -> bool {
    let crowd = CROWDS.iter().find(|(path, _)| control.path.contains(path));
    crowd.is_some_and(|(path, enough)| {
        let count = counted.entry(path).or_default();
        *count += 1;
        *count > *enough
    })
}

/// Fails where something changes without a press: every press of that screen would seem to do
/// something. The sign of a thread that works did so in the sidebar, and hid dead controls.
fn moves_by_itself(runtime: &mut Runtime<App>, screen: &str) {
    let mut changed = None;
    // Twice: what another process answers, as the one that reads a PDF, may come once.
    for _ in 0..2 {
        let before = seen(runtime);
        for _ in 0..30 {
            runtime.frame(FRAME);
        }
        let after = seen(runtime);
        if before == after {
            return;
        }
        changed = { before.lines().zip(after.lines()) }
            .find(|(before, after)| before != after)
            .map(|(before, after)| (before.to_owned(), after.to_owned()));
    }
    panic!("{screen} changes by itself: {changed:?}");
}

/// What the screen's controls do: the dead ones, and the ones shown as not to be pressed.
fn walk(
    screen: &'static str,
    taken: &Mutex<BTreeSet<String>>,
    dead: &mut BTreeSet<String>,
    off: &mut BTreeSet<String>,
) -> usize {
    let screens = Screens { screen };
    let mut shown = screens.open();
    let first = controls(&shown);
    let known: BTreeSet<_> = first.iter().map(place).collect();
    moves_by_itself(&mut shown, screen);
    let mut pressed = 0;
    let mut one = |parent: Option<&ElementInfo>, control: &ElementInfo| {
        let start = Instant::now();
        let (mut runtime, here) = screens.find(parent, control)?;
        let expected = chosen(&runtime, &here)
            || open_already(&runtime, &here)
            || only_drags(&here)
            || shown_in_the_tree(&runtime, &here)
            || pins_a_card(&runtime, &here)
            || list_is_beside(&runtime, &here)
            || start_is_open(&runtime, &here)
            || both_are_loading(&runtime, &here)
            || approval_is_in_sight(&runtime, &here)
            || answer_has_the_keyboard(&runtime, &here)
            || says_again(&runtime, parent, &here);
        let did = press(&mut runtime, &here)? || expected;
        pressed += 1;
        let after = parent.map_or_else(String::new, |parent| format!(" after {}", name(parent)));
        println!(
            "{screen}: {}{after}: {} in {}ms",
            name(control),
            if did { "did" } else { "DEAD" },
            start.elapsed().as_millis()
        );
        if !did {
            dead.insert(format!("{}{after}", name(control)));
        }
        Some((did, runtime))
    };
    let mut crowds = BTreeMap::new();
    for control in &first {
        if one_too_many(&mut crowds, control) {
            continue;
        }
        if control.disabled {
            off.insert(name(control));
            continue;
        }
        // What is covered here is left to a screen where it is not.
        if off_the_window(&shown, control) || is_covered(&shown, control) {
            continue;
        }
        if !first_to_press(taken, control) {
            continue;
        }
        let Some((true, opened)) = one(None, control) else {
            continue;
        };
        // What the press brought up.
        let mut opened = opened;
        stand(&mut opened);
        for next in controls(&opened) {
            if known.contains(&place(&next)) || one_too_many(&mut crowds, &next) {
                continue;
            }
            if off_the_window(&opened, &next) || is_covered(&opened, &next) {
                continue;
            }
            if !first_to_press(taken, &next) {
                continue;
            }
            if next.disabled {
                off.insert(name(&next));
                continue;
            }
            one(Some(control), &next);
        }
    }
    pressed
}

/// Controls that are right to do nothing here, each with why.
const EXPECTED: &[(&str, &str)] = &[
    // With "after": on the Summary this box has to do something.
    (
        "checkbox \"trim the wick\" after tab \"Timeline\"",
        "in the Timeline the description is only read, as in the web app; the Summary ticks it",
    ),
    (
        "tab \"Code\" after button \"Ask an agent: What if the write fails?\"",
        "the notice of what was done stands over the tabs until it is closed, as in the web app",
    ),
    (
        "button \"Stop 1: The lamp keeps its state, look closely\"",
        "the stop that is shown already: a press goes to its top, where the screen stands",
    ),
    (
        "button \"Stop 1: The lamp keeps its state, look closely\" after button \"Ask an agent: \
         What if the write fails?\"",
        "the same beside the new thread",
    ),
    (
        "button \"Record page\" after button \"Stop recording\"",
        "the message about the stopped movie lies over the button for its five seconds, as the web \
         app's toast does",
    ),
    (
        "button \"Open URL\" after button \"Move to tab\"",
        "an empty page that comes to a tab has the keyboard in its address already, which is where \
         the button leads",
    ),
    (
        "button \"Connect\"",
        "the screen already says what is wrong with its link, and says it again",
    ),
    (
        "button \"Remove project\" after button \"Remove project\"",
        "the question ignores a press for half a second, so that a double click does not answer it",
    ),
    (
        "button \"Delete now\" after button \"Delete now\"",
        "the question ignores a press for half a second, so that a double click does not answer it",
    ),
    (
        "button \"Allow retry\" after button \"Open thread\"",
        "its question stands already in the scene of it",
    ),
    (
        "button \"3 MCP servers need attention\"",
        "it leads to the page that is open already in the scene of it",
    ),
    (
        "button \"Claude v2.2.0 update failed. The update command exited with code 1.\"",
        "the same: the page of the providers",
    ),
    (
        "menuitem \"Snooze\"",
        "its times stand beside it already in the scene of them, and a press leaves them open, as in \
         the web app",
    ),
    (
        "button \"Rename…\"",
        "most scenes have no saved server whose name could be asked for",
    ),
    (
        "button \"Rename…\" after button \"Sharing & access\"",
        "the same",
    ),
    (
        "button \"Open on Tower\"",
        "the scene names Tower as a saved server, but there is none to go to",
    ),
    (
        "button \"Add to chat\" after menuitem \"Fill the window\"",
        "the file goes into the message, which is behind the file until every pane is shown again",
    ),
    (
        "button \"Shortcut permissions\"",
        "a thread of its own asks the desktop (`snapshot_linux.rs`), and no scene has one",
    ),
    ("button \"Install extension\"", "the same"),
    (
        "button \"Install helper\" after button \"Set up KDE Plasma capture\"",
        "the same",
    ),
    (
        "button \"Review changes\" after button \"Cancel\"",
        "the same",
    ),
    ("button \"Save shortcut\"", "the same"),
    (
        "button \"Reset zoom\"",
        "it shows the zoom, and a page that stands at 100 % already has nothing to reset, as in the \
         web app",
    ),
    (
        "button \"Audio unavailable. Open the file or retry playback.\"",
        "it tries again, and the scene still has no recording that could be played",
    ),
    ("button \"Play Whoosh\"", "it is heard, not seen"),
    ("button \"Play Click\"", "it is heard, not seen"),
    (
        "button \"SnapShot shortcut\"",
        "it waits for the keys already in the scene of it",
    ),
];

/// The same on one screen alone: on every other one the control has to do something.
const EXPECTED_ON: &[(&str, &str, &str)] = &[
    (
        "connect-remove",
        "button \"Remove Studio…\"",
        "its question is open already in the scene of it",
    ),
    (
        "connect-routes-remove",
        "button \"Remove Tailscale HTTPS route\"",
        "the same",
    ),
    (
        "machine-off-instead",
        "button \"Remove Tower…\"",
        "the same",
    ),
    (
        "import-sessions",
        "button \"Last 30 days\"",
        "those are ticked already when the list opens",
    ),
    ("shop-sessions", "button \"Last 30 days\"", "the same"),
    (
        "shop-sessions",
        "button \"All\"",
        "every session of it is from the last days, so all are ticked already",
    ),
];

/// The message about a device that asks another server lies over the machine of the new thread in
/// the details card, which can be chosen once it is closed.
#[test]
fn the_machine_of_a_new_thread_is_chosen_when_the_message_over_it_is_closed() {
    let mut runtime = Screens {
        screen: "connect-device-waits",
    }
    .open();
    let machine = "button \"Run on: Checking machines…\"";
    let under = { controls(&runtime).into_iter() }
        .find(|one| name(one) == machine && is_covered(&runtime, one));
    let under = under.expect("the message lies over it");
    let close = { controls(&runtime).into_iter() }
        .find(|one| one.path.contains("#0/notices:") && one.path.ends_with("/close"));
    let close = close.expect("the message of the other server");
    assert_eq!(press(&mut runtime, &close), Some(true));
    stand(&mut runtime);
    let here = { controls(&runtime).into_iter() }.find(|one| place(one) == place(&under));
    let here = here.expect("it is still there");
    assert!(!is_covered(&runtime, &here));
    assert_eq!(press(&mut runtime, &here), Some(true));
}

/// Only what the open pill lies over is left out, not what stands beside it at its height.
#[test]
fn what_stands_beside_the_open_pill_is_pressed() {
    let mut runtime = Screens {
        screen: "fold-approval",
    }
    .open();
    let find = |wanted: &str| {
        let found = { controls(&runtime).into_iter() }.find(|one| name(one).contains(wanted));
        found.unwrap_or_else(|| panic!("{wanted} is not there"))
    };
    let under = find("Waits for your approval: git push");
    let beside = find("button \"Working, 2\"");
    let pill = { runtime.elements().into_iter() }
        .find(|one| one.path.contains("/pill-place/") && one.label.as_deref() == Some("Activity"))
        .expect("the pill");
    let [_, top, _, height] = pill.rect;
    let middle = beside.rect[1] + beside.rect[3] / 2.0;
    assert!((top..top + height).contains(&middle), "{pill:?} {beside:?}");
    assert!(is_covered(&runtime, &under));
    assert!(!is_covered(&runtime, &beside));
    assert_eq!(press(&mut runtime, &beside), Some(true));
}

/// The tools of a device lie over its button for a screenshot, which works once they are closed.
#[test]
fn a_screenshot_is_saved_when_the_tools_over_its_button_are_closed() {
    let mut runtime = Screens {
        screen: "device-tools",
    }
    .open();
    let save = "button \"Save screenshot\"";
    let drawn = |runtime: &Runtime<App>| {
        { runtime.elements().into_iter() }.any(|one| name(&one) == save && !one.disabled)
    };
    let in_reach =
        |runtime: &Runtime<App>| { controls(runtime).into_iter() }.find(|one| name(one) == save);
    assert!(drawn(&runtime));
    assert!(in_reach(&runtime).is_none(), "the tools lie over it");
    runtime.click("device-tools-close");
    settle(&mut runtime);
    let here = in_reach(&runtime).expect("nothing lies over it");
    assert_eq!(press(&mut runtime, &here), Some(true));
}

/// The list of the models stands over the field and its buttons, and a press on it that none of its
/// rows takes ends there. The button under it works once it is closed.
#[test]
fn files_are_attached_when_the_list_over_the_button_is_closed() {
    let mut runtime = Screens {
        screen: "model-favourites",
    }
    .open();
    let attach = "button \"Attach files\"";
    let drawn = |runtime: &Runtime<App>, what: &dyn Fn(&ElementInfo) -> bool| {
        let all = runtime.elements().into_iter();
        all.filter(|one| !one.exiting).find(|one| what(one))
    };
    let button = drawn(&runtime, &|one| name(one) == attach).expect("it is drawn");
    let list = drawn(&runtime, &|one| one.key.as_deref() == Some("menu")).expect("a list");
    println!("the button {:?}, the list {:?}", button.rect, list.rect);
    let in_reach =
        |runtime: &Runtime<App>| { controls(runtime).into_iter() }.find(|one| name(one) == attach);
    assert!(in_reach(&runtime).is_none(), "the list lies over it");
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    let here = in_reach(&runtime).expect("nothing lies over it");
    assert_eq!(press(&mut runtime, &here), Some(true));
}

/// The list of the languages lies over the buttons of the last answer. A press beside it closes it, and
/// they are in reach.
#[test]
fn an_answer_is_copied_when_the_list_of_languages_over_its_button_is_closed() {
    let mut runtime = Screens {
        screen: "code-language",
    }
    .open();
    let middle = |one: &ElementInfo| {
        let [x, y, width, height] = one.rect;
        (x + width / 2.0, y + height / 2.0)
    };
    let list = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.find(|one| !one.exiting && one.key.as_deref().is_some_and(|key| key.ends_with(A_LIST)))
    };
    let [left, top, width, height] = list(&runtime).expect("the list is open").rect;
    let under = { runtime.elements().into_iter() }.find(|one| {
        let (x, y) = middle(one);
        name(one) == "button \"Copy answer\""
            && (left..left + width).contains(&x)
            && (top..top + height).contains(&y)
    });
    let under = under.expect("the button lies under the list");
    let in_reach = |runtime: &Runtime<App>| {
        { controls(runtime).into_iter() }.find(|one| place(one) == place(&under))
    };
    assert!(in_reach(&runtime).is_none(), "the list lies over it");

    let (_, y) = middle(&under);
    runtime.pointer_move(left + width + 40.0, y);
    runtime.pointer_down(left + width + 40.0, y);
    runtime.pointer_up(left + width + 40.0, y);
    settle(&mut runtime);
    assert!(list(&runtime).is_none(), "a press beside it closes it");
    let here = in_reach(&runtime).expect("nothing lies over it");
    assert_eq!(press(&mut runtime, &here), Some(true));
}

/// The step of this folder in the path of the open file.
fn step_of(runtime: &mut Runtime<App>, folder: &str) -> ElementInfo {
    runtime.update(|_, tx| tx.scroll_into_view(format!("step:{folder}")));
    // Not the second press of a double click.
    stand(runtime);
    let end = format!("/file-steps/step:{folder}/step");
    { controls(runtime).into_iter() }
        .find(|one| one.path.ends_with(&end))
        .expect("the step")
}

/// The walk takes the button of the settings for right as it is on every screen at their start, and on
/// no other.
#[test]
fn the_button_of_the_settings_leads_to_their_start() {
    for (screen, is_there) in [
        ("connect-settings", true),
        ("connect-settings-in", true),
        ("settings-home", true),
        ("connect-environments", false),
        ("connect-account", false),
    ] {
        let mut runtime = Screens { screen }.open();
        let mut all = controls(&runtime).into_iter();
        let button = all.find(|one| one.key.as_deref() == Some("open-settings"));
        let button = button.expect("the button");
        assert_eq!(start_is_open(&runtime, &button), is_there, "{screen}");
        assert_eq!(press(&mut runtime, &button), Some(!is_there), "{screen}");
        assert!(start_is_open(&runtime, &button), "{screen}");
    }
}

/// The walk takes the row of a question for right as it is only while the question's field has the
/// keyboard. From anywhere else a press brings it there, and another one leaves it there.
#[test]
fn the_row_of_a_question_brings_the_keyboard_to_its_answer() {
    for (screen, tab, field) in [
        ("question", false, "/pill-answer/"),
        ("question-files-side", false, "/side-field-aside/"),
        ("question-files-side", true, "/side-field-aside/"),
    ] {
        let mut runtime = Screens { screen }.open();
        let row = |runtime: &Runtime<App>| {
            let mut all = controls(runtime).into_iter();
            let row = all.find(|one| one.key.as_deref() == Some("question-waits"));
            row.expect("the row")
        };
        let is_there = |runtime: &Runtime<App>| {
            let at = focused(runtime);
            assert!(
                at.as_deref().is_some_and(|at| at.contains(field)),
                "{screen}, in a tab: {tab}: {at:?}"
            );
            assert!(answer_has_the_keyboard(runtime, &row(runtime)));
        };
        if tab {
            runtime.click("to-tab");
            settle(&mut runtime);
            stand(&mut runtime);
            is_there(&runtime);
        }
        runtime.update(|_, tx| tx.blur());
        settle(&mut runtime);
        let here = row(&runtime);
        assert!(!answer_has_the_keyboard(&runtime, &here), "{screen}");
        assert_eq!(press(&mut runtime, &here), Some(true), "{screen}: {tab}");
        is_there(&runtime);
        stand(&mut runtime);
        let here = row(&runtime);
        assert_eq!(press(&mut runtime, &here), Some(false), "{screen}: {tab}");
        is_there(&runtime);
    }
}

/// The walk takes the way back from a project for right as it is only while nothing is loaded. Once it
/// is, the press has to show the list.
#[test]
fn the_way_back_from_a_project_shows_the_list_once_it_is_loaded() {
    for (screen, leads_there, loading) in [
        ("project-filter", Some("manage:p1"), true),
        ("project-settings", None, false),
    ] {
        let mut runtime = Screens { screen }.open();
        if let Some(key) = leads_there {
            runtime.click(key);
            settle(&mut runtime);
            stand(&mut runtime);
        }
        let mut all = controls(&runtime).into_iter();
        let back = all.find(|one| one.key.as_deref() == Some("settings-back"));
        let back = back.expect("the way back");
        assert_eq!(both_are_loading(&runtime, &back), loading, "{screen}");
        assert_eq!(press(&mut runtime, &back), Some(!loading), "{screen}");
        let main = runtime.state.main().expect("the page");
        assert!(main.project_page().is_none(), "{screen}");
        assert_eq!(main.settings_page(), Some(Page::Projects), "{screen}");
    }
}

/// The walk takes a step whose folder the tree shows for right as it is: this is what the step does
/// where the tree is hidden, and where the folder is closed in it.
#[test]
fn a_step_of_a_files_path_shows_its_folder_in_the_tree_again() {
    let mut runtime = Screens {
        screen: "file-find",
    }
    .open();
    let here = step_of(&mut runtime, "src");
    assert!(shown_in_the_tree(&runtime, &here));

    runtime.click("file-explorer");
    settle(&mut runtime);
    let here = step_of(&mut runtime, "src");
    assert!(!shown_in_the_tree(&runtime, &here), "the tree is hidden");
    assert_eq!(press(&mut runtime, &here), Some(true));
    assert!(shown_in_the_tree(&runtime, &here));

    runtime.update(|app, _| app.main_mut().expect("main").toggle_folder_of_tree("src"));
    let here = step_of(&mut runtime, "src");
    assert!(
        !shown_in_the_tree(&runtime, &here),
        "the folder is closed in it"
    );
    assert_eq!(press(&mut runtime, &here), Some(true));
    assert!(shown_in_the_tree(&runtime, &here));
}

/// The same for a folder in a folder, whose path has a slash.
#[test]
fn a_step_two_folders_down_shows_its_folder_in_the_tree_again() {
    let mut runtime = Screens {
        screen: "many-tabs",
    }
    .open();
    let step = |runtime: &Runtime<App>| {
        let mut all = controls(runtime).into_iter();
        all.find(|one| one.path.contains("/file-steps/") && name(one) == "button \"harbour\"")
            .expect("the step")
    };
    let here = step(&runtime);
    assert!(shown_in_the_tree(&runtime, &here), "{}", here.path);
    runtime.click("file-explorer");
    settle(&mut runtime);
    stand(&mut runtime);
    let here = step(&runtime);
    assert!(!shown_in_the_tree(&runtime, &here), "the tree is hidden");
    assert_eq!(press(&mut runtime, &here), Some(true));
    assert!(shown_in_the_tree(&runtime, &here));
}

/// A folder that the tree does not list is no exception: where it is closed, the step asks the
/// server for it.
#[test]
fn a_step_of_a_files_path_asks_for_a_closed_folder_that_the_tree_does_not_list() {
    let mut runtime = Screens {
        screen: "file-markdown",
    }
    .open();
    let here = step_of(&mut runtime, "docs");
    assert!(shown_in_the_tree(&runtime, &here));

    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        assert!(main.tree().expect("a tree").lines().is_empty());
        main.toggle_folder_of_tree("docs");
        // What the scene left without an answer would not be asked twice.
        let Server::Scripted(actions) = &main.server else {
            panic!("a made-up server");
        };
        let method = "projects.listEntries";
        let asked = actions.iter().filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some(*number),
            _ => None,
        });
        for number in asked.collect::<Vec<_>>() {
            let refusal = Refusal {
                tag: NOT_REACHED.to_owned(),
                text: String::new(),
            };
            main.heard(Event::Answered {
                number,
                answer: Err(refusal),
            });
        }
    });
    let here = step_of(&mut runtime, "docs");
    assert!(!shown_in_the_tree(&runtime, &here), "the folder is closed");
    assert_eq!(press(&mut runtime, &here), Some(true));
    assert!(shown_in_the_tree(&runtime, &here));
}

/// The tree of another pane is not the file's.
#[test]
fn a_step_of_a_files_path_brings_up_its_own_tree_beside_a_pane_that_shows_one() {
    let mut runtime = Screens {
        screen: "many-tabs",
    }
    .open();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let file = main.pane();
        let mut panes = main.panes().into_iter();
        let other = panes.find(|pane| *pane != file).expect("another pane");
        main.focus_pane(other);
        main.open_files();
    });
    settle(&mut runtime);
    stand(&mut runtime);
    let trees = |runtime: &Runtime<App>| {
        let all = runtime.elements().into_iter();
        all.filter(|one| !one.exiting && one.key.as_deref() == Some("files-head"))
            .count()
    };
    assert_eq!(trees(&runtime), 2);
    let here = step_of(&mut runtime, "src");
    assert!(shown_in_the_tree(&runtime, &here), "{}", here.path);

    runtime.click("file-explorer");
    settle(&mut runtime);
    assert_eq!(trees(&runtime), 1);
    let here = step_of(&mut runtime, "src");
    assert!(!shown_in_the_tree(&runtime, &here), "its tree is hidden");
    assert_eq!(press(&mut runtime, &here), Some(true));
    assert!(shown_in_the_tree(&runtime, &here));
}

/// The threads that were asked to be settled, each with its server.
fn settles(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let app = &runtime.state;
    let shown = app.machines.current.as_deref().zip(app.main());
    let mut all = Vec::new();
    for (server, main) in shown.into_iter().chain(app.machines.every_parked_by_id()) {
        let Server::Scripted(actions) = &main.server else {
            continue;
        };
        for action in actions {
            if let Action::Call { call, .. } = action
                && call.payload["type"] == "thread.settle"
            {
                let thread = call.payload["threadId"].as_str().expect("a thread");
                all.push((server.to_owned(), thread.to_owned()));
            }
        }
    }
    all
}

/// Every server that has a row in the list is asked, one that is not among the saved machines too
/// (Reef here), and the walk sees it where nothing else changes: the pointer is on the row already
/// and the server has not answered.
#[test]
fn a_settle_of_any_server_in_the_list_is_seen() {
    for server in ["env-desk", "env-tower", "env-reef"] {
        let mut runtime = Screens {
            screen: "two-servers-linked",
        }
        .open();
        let shelf = { controls(&runtime).into_iter() }
            .find(|one| name(one) == "button \"Working, 5\"")
            .expect("the shelf");
        runtime.click(&shelf.path);
        settle(&mut runtime);
        stand(&mut runtime);
        let row = format!("/{server}:t2/card/");
        let button = { controls(&runtime).into_iter() }
            .find(|one| one.key.as_deref() == Some("row-settle") && one.path.contains(&row))
            .expect("its button");
        let (x, y) = spot(&runtime, &button);
        runtime.pointer_move(x, y);
        settle(&mut runtime);
        assert_eq!(settles(&runtime), []);
        assert_eq!(press(&mut runtime, &button), Some(true), "{server}");
        assert_eq!(settles(&runtime), [(server.to_owned(), "t2".to_owned())]);
    }
}

/// A file in a tab covers the message, which has a comment in it already.
#[test]
fn a_file_added_to_a_covered_message_joins_what_is_written_there() {
    let mut runtime = Screens {
        screen: "file-comments",
    }
    .open();
    runtime.click("to-tab");
    settle(&mut runtime);
    stand(&mut runtime);
    let written = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let thread = main.thread_id().expect("a thread");
        assert!(
            main.unsent_mark(thread, true),
            "the list says that it waits"
        );
        main.own_words(thread)
    };
    let before = written(&runtime);
    let add = { controls(&runtime).into_iter() }.find(|one| one.path.ends_with("file-add"));
    let add = add.expect("the button");
    assert_eq!(press(&mut runtime, &add), Some(true));
    let after = written(&runtime);
    assert!(after.starts_with(before.trim_end()), "{after}");
    assert!(after.len() > before.len(), "{after}");
}

/// As much as the main thread of the app has on macOS and Linux. The 2 MB of a thread are too few
/// without optimisations: "Connect" on the pairing screen needed between 2.25 and 2.5 MB.
pub(crate) const STACK: usize = 8 << 20;

// In parts, for the length: together they take 40 minutes at GitHub, where each part gets a machine of
// its own (`scripts/ci-slow-tests`).
#[test]
fn every_control_does_something_or_says_that_it_cannot_part_1() {
    every_control_of(0);
}

#[test]
fn every_control_does_something_or_says_that_it_cannot_part_2() {
    every_control_of(1);
}

#[test]
fn every_control_does_something_or_says_that_it_cannot_part_3() {
    every_control_of(2);
}

#[test]
fn every_control_does_something_or_says_that_it_cannot_part_4() {
    every_control_of(3);
}

#[test]
fn every_control_does_something_or_says_that_it_cannot_part_5() {
    every_control_of(4);
}

#[test]
fn every_control_does_something_or_says_that_it_cannot_part_6() {
    every_control_of(5);
}

/// Parts of [`every_control_of`]. Every screen is in one, whatever their number.
const PARTS: usize = 6;

fn every_control_of(part: usize) {
    let (pressed, dead) = press_all(screens().skip(part).step_by(PARTS));
    assert!(dead.is_empty(), "{pressed} presses, dead: {dead:#?}");
}

/// The screens whose controls are pressed.
pub(crate) fn screens() -> impl Iterator<Item = &'static str> {
    { scenes::ALL.iter() }
        .map(|(screen, _)| *screen)
        // The dark ones have the same controls, and the longest thread only takes long.
        .filter(|screen| !screen.ends_with("dark") && !is_long(screen))
}

/// Presses every control of these screens. How many presses that were, and what does nothing without
/// a reason, with the screens it is dead on.
pub(crate) fn press_all(
    screens: impl Iterator<Item = &'static str>,
) -> (usize, BTreeMap<String, Vec<&'static str>>) {
    let taken = &Mutex::new(BTreeSet::new());
    let left = &Mutex::new(screens.collect::<Vec<_>>().into_iter());
    let next = || {
        left.lock()
            .expect("nothing fails while it holds this")
            .next()
    };
    let one = |screen: &'static str| {
        let start = Instant::now();
        let (mut dead, mut off) = (BTreeSet::new(), BTreeSet::new());
        let pressed = walk(screen, taken, &mut dead, &mut off);
        println!(
            "{screen}: {pressed} presses in {}ms, dead: {dead:?}",
            start.elapsed().as_millis()
        );
        (screen, pressed, dead, off)
    };
    // As many screens at once as there are cores. All of a part at once kept 5 GB of windows.
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let walked: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = { 0..cores }
            .map(|_| {
                scope.spawn(|| {
                    let walk_next = |screen: &'static str| {
                        // Named after its screen: an overflow says nothing but the name of the thread.
                        let thread = std::thread::Builder::new()
                            .name(screen.to_owned())
                            .stack_size(STACK);
                        std::thread::scope(|scope| {
                            let walked = thread.spawn_scoped(scope, || one(screen));
                            let walked = walked.expect("a thread");
                            walked.join().expect("the walk of a screen")
                        })
                    };
                    std::iter::from_fn(next).map(walk_next).collect::<Vec<_>>()
                })
            })
            .collect();
        { workers.into_iter() }
            .flat_map(|worker| worker.join().expect("the walks of a core"))
            .collect()
    });
    let mut dead: BTreeMap<String, Vec<&'static str>> = BTreeMap::new();
    let mut off = BTreeSet::new();
    let mut pressed = 0;
    for (screen, presses, here, disabled) in walked {
        pressed += presses;
        off.extend(disabled);
        for control in here {
            if !is_expected(screen, &control) {
                dead.entry(control).or_default().push(screen);
            }
        }
    }
    println!("{pressed} presses; shown as disabled: {off:#?}");
    (pressed, dead)
}

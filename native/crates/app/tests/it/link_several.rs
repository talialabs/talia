//! Linking several machines at once from the map: "Tower" to "Attic" and "Porch", all made up.

use rune::{Key, KeyEvent, Mods, PhysicalInput, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::{LEAST_SIZE, scenes};
use talia_native_client::access::{Ask, Reply, Secret};
use talia_native_client::client::Event;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::machines_map::{asked, middle, named, press, rect, says, title};
use crate::tidy::click_holding;
use crate::{scene, settle};

const SHIFT: Mods = Mods {
    cmd: false,
    shift: true,
    ctrl: false,
    alt: false,
    logo: false,
};
pub(crate) const LINK: &str = "peerLinks.link";
const ALL: [&str; 4] = ["env-desk", "env-tower", "env-attic", "env-porch"];

/// What the server of a machine was asked about access: the codes, and the ends of codes.
pub(crate) fn access(runtime: &mut Runtime<App>, environment: &str) -> Vec<(u64, Ask)> {
    let main = runtime.state.screen_of_mut(environment).expect("a server");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let asked = actions.iter().filter_map(|action| match action {
        Action::Access { number, ask } if ask.changes() => Some((*number, ask.clone())),
        _ => None,
    });
    asked.collect()
}

fn hear(runtime: &mut Runtime<App>, environment: &str, event: Event) {
    let environment = environment.to_owned();
    runtime.update(move |app, _| {
        let main = app.screen_of_mut(&environment).expect("a server");
        main.heard(event);
    });
    settle(runtime);
}

/// Answers the last request for a code.
pub(crate) fn code(runtime: &mut Runtime<App>, environment: &str, words: &str) {
    let number = access(runtime, environment).last().expect("a code").0;
    let answer = Ok(Reply::PeerCode {
        id: format!("id-of-{words}"),
        code: Secret::new(words),
    });
    hear(runtime, environment, Event::Access { number, answer });
}

/// Refuses the last request for a code.
pub(crate) fn refuse_code(runtime: &mut Runtime<App>, environment: &str) {
    let number = access(runtime, environment).last().expect("a code").0;
    let answer = Err(Refusal {
        tag: String::new(),
        text: "It broke.".to_owned(),
    });
    hear(runtime, environment, Event::Access { number, answer });
}

/// Answers the last call of this method.
pub(crate) fn answer(
    runtime: &mut Runtime<App>,
    environment: &str,
    method: &str,
    answer: Result<Value, Refusal>,
) {
    let number = asked(runtime, environment, method).last().expect(method).0;
    hear(runtime, environment, Event::Answered { number, answer });
}

pub(crate) fn ends(id: &str) -> Ask {
    Ask::RevokeLink { id: id.to_owned() }
}

pub(crate) fn wants(access: &str) -> Ask {
    Ask::PeerCode {
        access: access.to_owned(),
    }
}

fn nothing_begun(runtime: &mut Runtime<App>) {
    for environment in ALL {
        if runtime.state.screen_of_mut(environment).is_none() {
            continue;
        }
        assert_eq!(access(runtime, environment), [], "{environment}");
        assert_eq!(asked(runtime, environment, LINK), [], "{environment}");
    }
}

pub(crate) fn off(runtime: &Runtime<App>, key: &str) -> bool {
    let all = named(runtime, key);
    all.first().expect(key).disabled
}

#[test]
fn every_machine_direction_and_access_is_read_before_anything_is_asked() {
    let mut runtime = scene("machines-map-several");
    assert_eq!(
        title(&runtime, "several-dialog"),
        "Link several machines from Tower"
    );
    let goes = "Tower to Attic · Supervised · https://env-attic.example.ts.net";
    assert!(says(&runtime, goes));
    assert!(says(&runtime, "Tower to Porch · Supervised"));
    assert!(says(&runtime, "What agents on Tower may do there"));
    // The one it is linked to already is not made anew.
    assert!(says(&runtime, "Already linked"));
    assert!(off(&runtime, "several-pick:env-desk"));
    press(&mut runtime, "several-access-trigger");
    press(&mut runtime, "several-access-option-read-only");
    assert!(says(&runtime, "Tower to Attic · Read only"));
    press(&mut runtime, "several-back");
    assert!(says(&runtime, "Tower to Attic, and Attic to Tower"));
    nothing_begun(&mut runtime);
    press(&mut runtime, "several-close");
    assert_eq!(named(&runtime, "several-dialog").len(), 0);
    nothing_begun(&mut runtime);
}

#[test]
fn what_agents_may_do_there_is_one_list_in_every_place() {
    const LEVELS: [&str; 5] = [
        "read-only",
        "approval-required",
        "auto-accept-edits",
        "auto",
        "full-access",
    ];
    for (place, list) in [
        ("machines-map-several", "several-access"),
        ("link-one", "link-access"),
        ("link-asked", "link-access"),
    ] {
        let mut runtime = scene(place);
        let level = |runtime: &Runtime<App>, level: &str| {
            !named(runtime, &format!("{list}-option-{level}")).is_empty()
        };
        assert!(!level(&runtime, "auto"), "{place} starts closed");
        press(&mut runtime, &format!("{list}-trigger"));
        for id in LEVELS {
            assert!(level(&runtime, id), "{place}: {id}");
        }
        // One reads what each means before it is chosen.
        assert!(says(&runtime, "Read projects and threads."), "{place}");
        // Escape closes the list and not the dialog under it, and the keyboard is on its button.
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(!level(&runtime, "auto"), "{place} closes");
        let button = named(&runtime, &format!("{list}-trigger"));
        assert_eq!(button.len(), 1, "{place}");
        assert!(button[0].focused, "{place}");
    }
}

/// Turns the wheel until `key` stands in the middle of the window, or as near as it goes: in a low
/// window it is under the edge of a dialog, or over that of the thread. The pointer is just left of
/// it, beside the list of machines, which scrolls by itself.
fn into_the_middle(runtime: &mut Runtime<App>, key: &str, high: f32) {
    for _ in 0..4 {
        let at = rect(runtime, key);
        runtime.wheel(at[0] - 6.0, high / 2.0, high / 2.0 - middle(at).1);
        settle(runtime);
    }
}

/// Presses `key` where it stands. `click` puts a thread that was scrolled at its end first.
fn press_there(runtime: &mut Runtime<App>, key: &str) {
    let (x, y) = middle(rect(runtime, key));
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

/// A second press at the same place closes the list and chooses nothing.
#[test]
fn the_list_of_levels_never_lies_over_its_button() {
    for (place, list) in [
        ("machines-map-several", "several-access"),
        ("link-one", "link-access"),
        ("link-asked", "link-access"),
        ("handoff-card-links", "handoff-access-waits"),
    ] {
        for size in [LEAST_SIZE, (1100.0, 360.0), (1100.0, 480.0), (400.0, 860.0)] {
            let what = format!("{place} in {size:?}");
            let home = tempfile::tempdir().expect("a folder");
            let mut runtime =
                crate::scene_with(home.path().to_path_buf(), place, size, || scenes::NOW);
            let trigger = format!("{list}-trigger");
            into_the_middle(&mut runtime, &trigger, size.1);
            press_there(&mut runtime, &trigger);
            let button = rect(&runtime, &trigger);
            let lies = rect(&runtime, &format!("{list}-content"));
            assert!(
                lies[1] >= button[1] + button[3] || lies[1] + lies[3] <= button[1],
                "{what}: {lies:?} over {button:?}"
            );
            let inside = lies[0] >= 0.0
                && lies[1] >= 0.0
                && lies[0] + lies[2] <= size.0
                && lies[1] + lies[3] <= size.1;
            assert!(inside, "{what}: {lies:?}");
            press_there(&mut runtime, &trigger);
            assert!(
                named(&runtime, &format!("{list}-option-")).is_empty(),
                "{what}"
            );
            assert!(
                says(&runtime, "Ask before commands and file changes."),
                "{what}"
            );
        }
    }
}

#[test]
fn the_list_of_levels_goes_when_links_are_made_and_stays_away() {
    let mut runtime = scene("machines-map-several");
    press(&mut runtime, "several-access-trigger");
    let open = |runtime: &Runtime<App>| !named(runtime, "several-access-option-").is_empty();
    assert!(open(&runtime));
    runtime.update(|app, _| {
        let plan = app.link_plan().expect("two machines are picked");
        app.link_planned(&plan);
    });
    settle(&mut runtime);
    assert!(!open(&runtime), "while they are linked");
    assert!(off(&runtime, "several-access-trigger"));
    for environment in ["env-attic", "env-porch"] {
        refuse_code(&mut runtime, environment);
    }
    settle(&mut runtime);
    assert!(
        !off(&runtime, "several-access-trigger"),
        "the run has ended"
    );
    assert!(!open(&runtime), "after it");
}

#[test]
fn each_machine_gets_a_code_of_its_own_and_says_what_came_of_it() {
    let mut runtime = scene("machines-map-several");
    press(&mut runtime, "several-access-trigger");
    press(&mut runtime, "several-access-option-auto");
    press(&mut runtime, "several-link");
    for environment in ["env-attic", "env-porch"] {
        let all = access(&mut runtime, environment);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].1, wants("auto"));
    }
    assert_eq!(access(&mut runtime, "env-desk"), []);
    assert_eq!(asked(&mut runtime, "env-tower", LINK), []);

    code(&mut runtime, "env-attic", "ATTIC-CODE");
    let sent = asked(&mut runtime, "env-tower", LINK);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1,
        json!({"url": "https://env-attic.example.ts.net", "pairingCode": "ATTIC-CODE",
            "access": "auto", "expectedEnvironmentId": "env-attic", "expectedLabel": "Attic"})
    );
    assert!(!says(&runtime, "ATTIC-CODE"));
    answer(&mut runtime, "env-tower", LINK, Ok(json!({})));
    assert!(says(&runtime, "Linked"));
    // One that is linked keeps nothing to end.
    assert_eq!(access(&mut runtime, "env-attic").len(), 1);

    code(&mut runtime, "env-porch", "PORCH-CODE");
    let refusal = Refusal {
        tag: "PeerLinkError".to_owned(),
        text: "Porch did not answer.".to_owned(),
    };
    answer(&mut runtime, "env-tower", LINK, Err(refusal));
    assert!(says(&runtime, "Could not link: Porch did not answer."));
    let ended = access(&mut runtime, "env-porch");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-PORCH-CODE"));

    // Until it is known again which links there are, nothing can be linked a second time.
    assert!(off(&runtime, "several-link"));
    let links = json!({"links": [{"environmentId": "env-attic", "label": "Attic",
        "access": "auto", "status": "reachable", "urls": ["https://env-attic.example.ts.net"],
        "linkedAt": "2026-01-05T09:00:00.000Z", "expiresAt": "2027-03-20T12:00:00.000Z",
        "lastReachedAt": null, "lastError": null}]});
    // The dialog's own request, and the map's before it.
    for (number, _) in asked(&mut runtime, "env-tower", "peerLinks.list") {
        let answer = Ok(links.clone());
        hear(
            &mut runtime,
            "env-tower",
            Event::Answered { number, answer },
        );
    }
    assert!(says(&runtime, "Linked 1 of 2."));
    press(&mut runtime, "several-link");
    assert_eq!(access(&mut runtime, "env-attic").len(), 1, "not again");
    let again = access(&mut runtime, "env-porch");
    assert_eq!(again.last().expect("a code").1, wants("auto"));
}

#[test]
fn a_machine_that_is_another_one_since_the_press_gets_no_link_and_is_named() {
    let mut runtime = scene("machines-map-several");
    press(&mut runtime, "several-link");
    runtime.update(|app, _| {
        let porch = app.screen_of_mut("env-porch").expect("Porch");
        porch.environment = "Cellar".into();
        let known = app.machines.known.iter_mut();
        let attic = { known }.find(|one| one.environment_id == "env-attic");
        attic.expect("Attic").origin = "https://elsewhere.example.test".to_owned();
    });
    code(&mut runtime, "env-porch", "PORCH-CODE");
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    assert_eq!(asked(&mut runtime, "env-tower", LINK), []);
    for (environment, id) in [
        ("env-porch", "id-of-PORCH-CODE"),
        ("env-attic", "id-of-ATTIC-CODE"),
    ] {
        let all = access(&mut runtime, environment);
        assert_eq!(all.last().expect("an end").1, ends(id));
        let said = named(&runtime, &format!("several-status:{environment}"));
        let words = said[0].text.as_deref().unwrap_or_default();
        assert!(
            words.contains("another one since you pressed Link"),
            "{words}"
        );
    }
}

#[test]
fn a_dialog_that_goes_ends_the_codes_that_are_on_their_way() {
    let mut runtime = scene("machines-map-several");
    press(&mut runtime, "several-link");
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    // It cannot be closed while machines are being linked, but the settings can go.
    assert!(off(&runtime, "several-close"));
    runtime.update(|app, _| app.main_mut().expect("the screen").close_settings());
    settle(&mut runtime);
    let ended = access(&mut runtime, "env-attic");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-ATTIC-CODE"));
    // One that comes later is not used.
    code(&mut runtime, "env-porch", "PORCH-CODE");
    let ended = access(&mut runtime, "env-porch");
    assert_eq!(ended.last().expect("an end").1, ends("id-of-PORCH-CODE"));
    assert_eq!(asked(&mut runtime, "env-tower", LINK).len(), 1);
    // What came of the one that was sent is still said.
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "ATTIC-CODE".to_owned(),
    };
    answer(&mut runtime, "env-tower", LINK, Err(lost));
    assert!(says(&runtime, "Could not link Tower to Attic"));
    assert!(!says(&runtime, "ATTIC-CODE"));
}

#[test]
fn a_link_back_is_made_there_with_a_code_from_here() {
    let mut runtime = scene("machines-map-several");
    press(&mut runtime, "several-pick:env-porch");
    press(&mut runtime, "several-back");
    press(&mut runtime, "several-link");
    assert_eq!(access(&mut runtime, "env-porch"), []);
    code(&mut runtime, "env-attic", "ATTIC-CODE");
    assert_eq!(access(&mut runtime, "env-tower"), [], "not before the link");
    answer(&mut runtime, "env-tower", LINK, Ok(json!({})));
    let of_tower = access(&mut runtime, "env-tower");
    assert_eq!(
        of_tower.last().expect("a code").1,
        wants("approval-required")
    );
    code(&mut runtime, "env-tower", "TOWER-CODE");
    let sent = asked(&mut runtime, "env-attic", LINK);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["pairingCode"], "TOWER-CODE");
    assert_eq!(sent[0].1["expectedEnvironmentId"], "env-tower");
    answer(&mut runtime, "env-attic", LINK, Ok(json!({})));
    assert!(says(&runtime, "Linked both ways"));
}

#[test]
fn only_a_session_that_may_make_codes_there_links_a_machine() {
    let mut runtime = scene("machines-map-several");
    runtime.update(|app, _| {
        let of = |app: &mut App, id: &str, may| {
            app.screen_of_mut(id).expect(id).handoff.may_link = may;
        };
        of(app, "env-attic", Some(false));
        of(app, "env-porch", None);
    });
    settle(&mut runtime);
    assert!(says(
        &runtime,
        "Your session there cannot create pairing codes"
    ));
    assert!(says(&runtime, "Not known whether your session there can"));
    assert!(off(&runtime, "several-link"));
    // Nor one that may not link the machine it starts from.
    runtime.update(|app, _| {
        for id in ["env-attic", "env-porch"] {
            app.screen_of_mut(id).expect(id).handoff.may_link = Some(true);
        }
        app.screen_of_mut("env-tower")
            .expect("Tower")
            .handoff
            .may_link = Some(false);
    });
    settle(&mut runtime);
    assert!(off(&runtime, "several-link"));
    assert!(says(&runtime, "your session there may not link machines"));
    nothing_begun(&mut runtime);
}

#[test]
fn machines_are_picked_on_the_map_with_shift_the_space_bar_and_a_box() {
    let mut runtime = scene("machines-map-picked");
    assert!(says(&runtime, "2 selected"));
    assert!(says(
        &runtime,
        "Shift-click or Shift-drag to select several"
    ));
    press(&mut runtime, "map-pick-none");
    assert!(!says(&runtime, "selected"));
    click_holding(&mut runtime, "map-node:env:env-attic", SHIFT);
    assert!(says(&runtime, "1 selected"));
    let name = named(&runtime, "map-node:env:env-attic")[0]
        .accessible_name
        .clone();
    assert!(name.expect("a name").ends_with(", selected"));
    click_holding(&mut runtime, "map-node:env:env-attic", SHIFT);
    assert!(!says(&runtime, "1 selected"));

    press(&mut runtime, "map-node:env:env-porch");
    runtime.key(KeyEvent::from(Key::Text(" ".to_owned())));
    settle(&mut runtime);
    assert!(says(&runtime, "1 selected"));
    press(&mut runtime, "map-pick-none");

    let [x, y, width, height] = rect(&runtime, "map-canvas");
    runtime.physical_input(PhysicalInput::Modifiers(SHIFT));
    runtime.pointer_move(x + 2.0, y + 2.0);
    runtime.pointer_down(x + 2.0, y + 2.0);
    runtime.pointer_move(x + width / 2.0, y + height / 2.0);
    settle(&mut runtime);
    assert_eq!(named(&runtime, "map-box").len(), 1);
    runtime.pointer_move(x + width - 2.0, y + height - 2.0);
    runtime.pointer_up(x + width - 2.0, y + height - 2.0);
    runtime.physical_input(PhysicalInput::Modifiers(Mods::default()));
    settle(&mut runtime);
    assert_eq!(named(&runtime, "map-box").len(), 0);
    // All but this app, and none that is folded into a group.
    let drawn = named(&runtime, "map-node:env:");
    let drawn = drawn.iter().filter(|one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.matches(':').count() == 2
    });
    assert!(says(&runtime, &format!("{} selected", drawn.count())));
    nothing_begun(&mut runtime);
}

#[test]
fn a_plus_let_go_on_a_picked_machine_opens_the_dialog_for_all_of_them() {
    let mut runtime = scene("machines-map-picked");
    let (x, y) = middle(rect(&runtime, "map-plus:env:env-tower"));
    let (to_x, to_y) = middle(rect(&runtime, "map-node:env:env-porch"));
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + 8.0, y);
    runtime.pointer_move(to_x, to_y);
    settle(&mut runtime);
    assert!(says(&runtime, "Link Tower to 2 machines…"));
    runtime.pointer_up(to_x, to_y);
    settle(&mut runtime);
    assert_eq!(
        title(&runtime, "several-dialog"),
        "Link several machines from Tower"
    );
    // Only those that were picked are listed.
    assert_eq!(named(&runtime, "several-pick:").len(), 2);
    nothing_begun(&mut runtime);
}

#[test]
fn a_group_known_only_from_links_is_linked_one_by_one_with_codes() {
    let mut runtime = scene("machines-map-found");
    runtime.update(|app, _| {
        app.machines.map.chosen = None;
    });
    settle(&mut runtime);
    let (x, y) = middle(rect(&runtime, "map-plus:env:env-tower"));
    let stack = named(&runtime, "map-stack:")[0].key.clone().expect("a key");
    let (to_x, to_y) = middle(rect(&runtime, &stack));
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + 8.0, y);
    runtime.pointer_move(to_x, to_y);
    settle(&mut runtime);
    assert!(says(&runtime, "30 machines each need a pairing code"));
    runtime.pointer_up(to_x, to_y);
    settle(&mut runtime);
    assert_eq!(named(&runtime, "several-dialog").len(), 0);
    press(&mut runtime, "map-with-code:env:env-node-7");
    assert_eq!(title(&runtime, "link-dialog"), "Link Tower to Node 7");
    nothing_begun(&mut runtime);
}

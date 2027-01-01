//! The light that runs over a title while the server writes another (`ActivityShimmerOverlay`).

use std::sync::Arc;

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native::app::row_layout::Edit;
use talia_native_client::row_layout::Line;
use talia_native_client::shell::Section;

use crate::at_rest::step;
use crate::list_motion::{put, told};
use crate::short_drag::short;
use crate::tidy::full_list;
use crate::{goes_on, later, scene, scene_timed, settle};

fn retitles(runtime: &mut Runtime<App>, on: bool) {
    told(runtime, |shell| {
        let row = { shell.threads.iter_mut() }.find(|row| row.id == "t29");
        let row = Arc::make_mut(row.expect("the thread"));
        row.retitling = on;
        row.retitling_since = on.then(goes_on);
    });
    settle(runtime);
}

/// The words of the title as they are drawn, the light's last.
fn titles(runtime: &Runtime<App>) -> Vec<ElementInfo> {
    let mut all = runtime.elements();
    all.retain(|one| {
        one.path.contains("t29/card") && one.path.contains("/titled/") && one.text.is_some()
    });
    all
}

fn light(runtime: &Runtime<App>) -> Option<[f32; 4]> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.path.contains("t29/card") && one.loop_phase.is_some())
        .map(|one| one.rect)
}

#[test]
fn a_light_runs_over_a_title_that_is_written_anew_and_its_words_stay() {
    for (short_list, section) in [
        (false, Section::Active),
        (false, Section::Settled),
        (true, Section::Active),
        (true, Section::Settled),
    ] {
        let what = format!("short list: {short_list}, {section:?}");
        let (mut runtime, _folder) = if short_list {
            let (runtime, folder) = short("several");
            (runtime, Some(folder))
        } else {
            (scene("several"), None)
        };
        full_list(&mut runtime, &[]);
        told(&mut runtime, |shell| {
            shell.threads.truncate(4);
            put(shell, "t29", section);
        });
        settle(&mut runtime);
        if runtime.find("t29/card").is_none() {
            runtime.click(if short_list {
                "section-Settled"
            } else {
                "Settled"
            });
        }
        assert_eq!(light(&runtime), None, "{what}");
        retitles(&mut runtime, true);
        let first = light(&runtime).expect("the light");
        let [below, .., over] = &titles(&runtime)[..] else {
            panic!("{what}: the title is not there twice");
        };
        // One may be as wide as its words and the other as its place.
        let place = |one: &ElementInfo| [one.rect[0], one.rect[1], one.rect[3]];
        assert_eq!(place(below), place(over), "{what}");
        assert_ne!(below.text_color, over.text_color, "{what}");
        // Four times a fifth of its way: it is never where it began.
        for _ in 0..4 {
            runtime.frame(0.44);
            let now = light(&runtime).expect("the light");
            assert!((now[0] - first[0]).abs() > 20.0, "{what}: {now:?}");
            for one in titles(&runtime) {
                let gone = (one.rect[0] - below.rect[0]).abs();
                assert!(gone < 0.1, "{what}: {:?} {:?}", one.rect, below.rect);
            }
        }
        retitles(&mut runtime, false);
        assert_eq!(light(&runtime), None, "{what}");
    }
}

/// The plain title is there in the first frame, whole and alone, also where other words have come.
#[test]
fn what_is_written_takes_the_place_of_the_light_in_one_frame() {
    for short_list in [false, true] {
        let (mut runtime, _folder) = if short_list {
            let (runtime, folder) = short("several");
            (runtime, Some(folder))
        } else {
            (scene("several"), None)
        };
        full_list(&mut runtime, &[]);
        let shown = |runtime: &Runtime<App>| {
            let mut all = runtime.elements();
            all.retain(|one| one.path.contains("t29/card") && one.path.contains("/titled"));
            all.retain(|one| one.text.is_some());
            let all = all.into_iter();
            all.map(|one| (one.text.unwrap_or_default(), one.opacity))
                .collect::<Vec<_>>()
        };
        // The short list has it a second time, for the pointer.
        let before = shown(&runtime);
        for name in ["Tide table 29", "Ebb and flood"] {
            retitles(&mut runtime, true);
            assert!(shown(&runtime).len() > before.len(), "{short_list}");
            told(&mut runtime, |shell| {
                let row = { shell.threads.iter_mut() }.find(|row| row.id == "t29");
                let row = Arc::make_mut(row.expect("the thread"));
                name.clone_into(&mut row.title);
                row.retitling = false;
                row.retitling_since = None;
            });
            runtime.frame(1.0 / 60.0);
            let plain = before.iter().map(|(_, seen)| (name.to_owned(), *seen));
            let plain: Vec<_> = plain.collect();
            assert_eq!(shown(&runtime), plain, "short list: {short_list}");
        }
    }
}

/// With a spacer behind it the title has no room of its own, only what the others leave.
#[test]
fn a_long_title_ends_where_it_did_while_it_is_written_anew() {
    for spaced in [false, true] {
        let mut runtime = scene("several");
        full_list(&mut runtime, &[]);
        if spaced {
            runtime.update(|app, _| {
                app.edit_rows(&Edit::Move("time".into(), Line::Middle, 1));
                app.edit_rows(&Edit::Spacer(Line::Middle, 1));
            });
        }
        let name = "Tide table of every harbour between the two lighthouses";
        told(&mut runtime, |shell| {
            let row = { shell.threads.iter_mut() }.find(|row| row.id == "t29");
            name.clone_into(&mut Arc::make_mut(row.expect("the thread")).title);
        });
        settle(&mut runtime);
        let ends = |runtime: &Runtime<App>| -> Vec<f32> {
            let mut all = runtime.elements();
            all.retain(|one| one.path.contains("t29/card") && one.text.as_deref() == Some(name));
            all.iter().map(|one| one.rect[0] + one.rect[2]).collect()
        };
        let before = ends(&runtime);
        assert_eq!(before.len(), 1, "spaced: {spaced}");
        retitles(&mut runtime, true);
        let now = ends(&runtime);
        assert_eq!(now.len(), 2, "spaced: {spaced}");
        for end in now {
            assert!(
                (end - before[0]).abs() < 0.6,
                "spaced: {spaced}: {end} {before:?}"
            );
        }
    }
}

/// A scene has no server that is watched for the time, so the window is told of it.
fn goes_on_by(runtime: &mut Runtime<App>, seconds: f64) {
    later(seconds);
    runtime.update(|app, _| app.now = app.time());
    settle(runtime);
}

/// The server may have lost it, and says nothing then.
#[test]
fn the_light_goes_out_when_no_title_comes() {
    let mut runtime = scene_timed("several", goes_on);
    full_list(&mut runtime, &[]);
    retitles(&mut runtime, true);
    goes_on_by(&mut runtime, 179.0);
    assert!(light(&runtime).is_some());
    assert_ne!(step(&mut runtime), Ok(false));
    goes_on_by(&mut runtime, 2.0);
    assert_eq!(light(&runtime), None);
    // Nothing else moves here, and nothing of the light is left that has the window drawn.
    assert_eq!(step(&mut runtime), Ok(false));
}

/// Everything lands at once when a thread is opened, which ends what runs a number of times.
#[test]
fn the_light_goes_on_when_everything_lands_at_once() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    retitles(&mut runtime, true);
    runtime.update(|_, tx| tx.settle_keep_scroll());
    settle(&mut runtime);
    let before = light(&runtime).expect("the light");
    runtime.frame(0.44);
    assert_ne!(light(&runtime), Some(before));
}

#[test]
fn the_light_rests_with_reduced_motion_and_while_the_user_is_in_another_app() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    retitles(&mut runtime, true);
    assert!(light(&runtime).is_some());
    runtime.window_focus(false);
    settle(&mut runtime);
    assert_eq!(light(&runtime), None);
    runtime.window_focus(true);
    settle(&mut runtime);
    assert!(light(&runtime).is_some());
    runtime.set_system_reduced_motion(true);
    settle(&mut runtime);
    assert_eq!(light(&runtime), None);
}

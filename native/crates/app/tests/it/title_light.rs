//! The light that runs over a title while the server writes another (`ActivityShimmerOverlay`).

use std::sync::Arc;

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native_client::shell::Section;

use crate::list_motion::{put, told};
use crate::short_drag::short;
use crate::tidy::full_list;
use crate::{scene, settle};

fn retitles(runtime: &mut Runtime<App>, on: bool) {
    told(runtime, |shell| {
        let row = { shell.threads.iter_mut() }.find(|row| row.id == "t29");
        Arc::make_mut(row.expect("the thread")).retitling = on;
    });
    settle(runtime);
}

/// The words of the title as they are drawn, the light's last.
fn titles(runtime: &Runtime<App>) -> Vec<ElementInfo> {
    let mut all = runtime.elements();
    all.retain(|one| {
        one.path.contains("t29/card") && one.path.contains("/light/") && one.text.is_some()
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
